//! Live terminal presentation for embedded shell asks.
//!
//! The renderer state and frame computation are pure, testable functions;
//! this module's terminal wrapper only adds the TTY/VT checks, the 100 ms
//! ticker and the cursor-up redraw.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::command_render::{render_running, render_running_full, render_settled};
use gev_ai::client::{EditDiff, Usage};
use gev_ai::display::reasoning_paragraphs;
use gev_ai::exec::ExecutionId;
use gev_ai::session::round_status::compact_duration;
use gev_ai::session::{
    DirectEditDiff, FileChange, FileChangeClassification, FileChangeSource, Outcome, Session,
    TurnSummary, UsageSums,
};
use unicode_width::UnicodeWidthChar;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GRAY: &str = "\x1b[90m";
const WHITE: &str = "\x1b[37m";
const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const THINKING_WORDS: [&str; 3] = ["thinking", "cooking", "let me cook"];
const TICK: Duration = Duration::from_millis(100);
const FALLBACK_WIDTH: usize = 80;
const SUMMARY_HEADER: &str = "TURN SUMMARY";
const SUMMARY_FILE_LIMIT: usize = 10;
const EDIT_DIFF_LINE_LIMIT: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    Ansi,
    Plain,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TurnFiles {
    created: u64,
    modified: u64,
    deleted: u64,
    added: u64,
    removed: u64,
    created_names: BTreeSet<String>,
    modified_names: BTreeSet<String>,
    deleted_names: BTreeSet<String>,
}

impl TurnFiles {
    fn accumulate(&mut self, files: &[FileChange]) {
        for file in files {
            match file.classification {
                FileChangeClassification::Created => {
                    self.created = self.created.saturating_add(1);
                    self.created_names.insert(file.path.clone());
                }
                FileChangeClassification::Modified => {
                    self.modified = self.modified.saturating_add(1);
                    self.modified_names.insert(file.path.clone());
                }
                FileChangeClassification::Deleted => {
                    self.deleted = self.deleted.saturating_add(1);
                    self.deleted_names.insert(file.path.clone());
                }
            }
            self.added = self.added.saturating_add(file.added_lines);
            self.removed = self.removed.saturating_add(file.removed_lines);
        }
    }

    fn changed(&self) -> bool {
        self.created + self.modified + self.deleted > 0
    }

    fn line(&self) -> Option<String> {
        if !self.changed() {
            return None;
        }
        let mut kinds = Vec::new();
        if self.created > 0 {
            kinds.push(format!("{} created", self.created));
        }
        if self.modified > 0 {
            kinds.push(format!("{} modified", self.modified));
        }
        if self.deleted > 0 {
            kinds.push(format!("{} deleted", self.deleted));
        }
        Some(format!(
            "files {} · +{} −{}",
            kinds.join(" · "),
            self.added,
            self.removed
        ))
    }

    fn summary_file_lines(&self) -> Vec<String> {
        self.labeled_summary_file_lines("files")
    }

    fn labeled_summary_file_lines(&self, label: &str) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(line) = self.line() {
            lines.push(line.replacen("files", label, 1));
        }
        for (kind, names) in [
            ("created", &self.created_names),
            ("modified", &self.modified_names),
            ("deleted", &self.deleted_names),
        ] {
            for path in names {
                lines.push(format!("  {kind} {path}"));
            }
        }
        lines
    }
}

fn plural(count: u64, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

/// One compaction for every duration the summary prints: tenths under a
/// minute, then minutes and hours, so a long session total stays readable.

fn paint(style: Style, body: String) -> String {
    match style {
        Style::Ansi => format!("{GRAY}{body}{RESET}"),
        Style::Plain => body,
    }
}

/// Build one display line from plain text and coloured spans. Plain mode
/// emits the text byte-for-byte with no escapes.
struct LineBuilder {
    style: Style,
    base: &'static str,
    text: String,
}

impl LineBuilder {
    fn new(style: Style, base: &'static str) -> Self {
        let mut text = String::new();
        if style == Style::Ansi {
            text.push_str(base);
        }
        Self { style, base, text }
    }

    fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn colored(&mut self, color: &str, text: &str) {
        match self.style {
            Style::Plain => self.text.push_str(text),
            Style::Ansi => {
                self.text.push_str(color);
                self.text.push_str(text);
                self.text.push_str(RESET);
                self.text.push_str(self.base);
            }
        }
    }

    fn finish(mut self) -> String {
        if self.style == Style::Ansi {
            self.text.push_str(RESET);
        }
        self.text
    }
}

fn file_kind(file: &FileChange) -> (&'static str, &'static str) {
    match file.classification {
        FileChangeClassification::Created => ("created", GREEN),
        FileChangeClassification::Modified => ("modified", YELLOW),
        FileChangeClassification::Deleted => ("deleted", RED),
    }
}

fn file_row(file: &FileChange, style: Style) -> String {
    let (kind, kind_color) = file_kind(file);
    let mut line = LineBuilder::new(style, GRAY);
    line.push("  ");
    line.colored(&format!("{BOLD}{kind_color}"), kind);
    line.push(" ");
    line.colored(&format!("{BOLD}{WHITE}"), &file.path);
    line.push(" · ");
    if file.binary {
        line.push("binary");
    } else {
        match file.classification {
            FileChangeClassification::Created => {
                line.colored(&format!("{BOLD}{GREEN}"), &format!("+{}", file.added_lines));
            }
            FileChangeClassification::Modified => {
                line.colored(&format!("{BOLD}{GREEN}"), &format!("+{}", file.added_lines));
                line.push(" ");
                line.colored(&format!("{BOLD}{RED}"), &format!("−{}", file.removed_lines));
            }
            FileChangeClassification::Deleted => {
                line.colored(&format!("{BOLD}{RED}"), &format!("−{}", file.removed_lines));
            }
        }
    }
    line.finish()
}

fn file_rows(files: &[FileChange], style: Style) -> Vec<String> {
    let shown = files.len().min(SUMMARY_FILE_LIMIT);
    let mut lines: Vec<String> = files[..shown]
        .iter()
        .map(|file| file_row(file, style))
        .collect();
    if files.len() > SUMMARY_FILE_LIMIT {
        let remaining = files.len() - SUMMARY_FILE_LIMIT;
        lines.push(paint(
            style,
            format!(
                "  … and {} more {}",
                remaining,
                if remaining == 1 { "file" } else { "files" }
            ),
        ));
    }
    lines
}

fn direct_diff_rows(
    direct_diff: Option<&DirectEditDiff>,
    mode: EditDiff,
    style: Style,
) -> Vec<String> {
    if mode == EditDiff::Off {
        return Vec::new();
    }
    let Some(direct_diff) = direct_diff else {
        return Vec::new();
    };
    let diff = match direct_diff {
        DirectEditDiff::Available(diff) => diff,
        DirectEditDiff::Redacted => {
            return vec![direct_diff_omission_row("secret content redacted", style)]
        }
        DirectEditDiff::OmittedSize => {
            return vec![direct_diff_omission_row("exceeds 1 MiB cap", style)]
        }
        DirectEditDiff::UnsafeToScrub => {
            return vec![direct_diff_omission_row("cannot scrub secrets safely", style)]
        }
    };
    let body_lines: Vec<&str> = diff
        .lines()
        .filter(|line| !line.starts_with("--- ") && !line.starts_with("+++ "))
        .collect();
    match mode {
        EditDiff::Off => Vec::new(),
        EditDiff::Summary => body_lines
            .into_iter()
            .filter(|line| line.starts_with("@@"))
            .take(EDIT_DIFF_LINE_LIMIT)
            .map(|line| hunk_header_row(line, style))
            .collect(),
        EditDiff::Full => {
            let total = body_lines.len();
            let mut rows: Vec<String> = body_lines
                .into_iter()
                .take(EDIT_DIFF_LINE_LIMIT)
                .map(|line| unified_diff_row(line, style))
                .collect();
            if total > EDIT_DIFF_LINE_LIMIT {
                let remaining = total - EDIT_DIFF_LINE_LIMIT;
                rows.push(paint(
                    style,
                    format!(
                        "  … diff truncated · {} more {}",
                        remaining,
                        if remaining == 1 { "line" } else { "lines" }
                    ),
                ));
            }
            rows
        }
    }
}

fn direct_diff_omission_row(reason: &str, style: Style) -> String {
    let mut line = LineBuilder::new(style, GRAY);
    line.push("  ");
    line.colored(YELLOW, &format!("diff omitted · {reason}"));
    line.finish()
}

fn hunk_header_row(line: &str, style: Style) -> String {
    let mut row = LineBuilder::new(style, GRAY);
    row.push("  ");
    row.colored(&format!("{BOLD}{WHITE}"), line);
    row.finish()
}

fn unified_diff_row(line: &str, style: Style) -> String {
    if line.starts_with("@@") {
        return hunk_header_row(line, style);
    }
    let mut row = LineBuilder::new(style, GRAY);
    row.push("  ");
    if line.starts_with('+') {
        row.colored(&format!("{BOLD}{GREEN}"), line);
    } else if line.starts_with('-') {
        row.colored(&format!("{BOLD}{RED}"), line);
    } else {
        row.push(line);
    }
    row.finish()
}

fn compact_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= MB {
        let text = format!("{:.1}", value / MB);
        format!("{} MB", text.strip_suffix(".0").unwrap_or(&text))
    } else if value >= KB {
        let text = format!("{:.1}", value / KB);
        format!("{} KB", text.strip_suffix(".0").unwrap_or(&text))
    } else {
        format!("{bytes} B")
    }
}

fn format_cost(cost: f64) -> String {
    if cost < 1.0 {
        format!("${cost:.4}")
    } else {
        format!("${cost:.2}")
    }
}

fn hit_percent(cache_read: u64, input: u64) -> u64 {
    if input == 0 {
        0
    } else {
        ((cache_read as f64 / input as f64) * 100.0).round() as u64
    }
}

struct TurnDisplay {
    provider: String,
    model: String,
    context_window: Option<u64>,
    context_management: bool,
    collapse_trigger_percent: u64,
    turn_summary: bool,
    edit_diff: EditDiff,
    log_path: Option<PathBuf>,
    files: TurnFiles,
    direct_edits: TurnFiles,
}

impl TurnDisplay {
    fn new(provider: &str, model: &str, context_window: Option<u64>) -> Self {
        Self {
            provider: provider.to_string(),
            model: model.to_string(),
            context_window,
            context_management: true,
            collapse_trigger_percent: gev_ai::client::DEFAULT_COLLAPSE_TRIGGER_PERCENT,
            turn_summary: true,
            edit_diff: EditDiff::default(),
            log_path: None,
            files: TurnFiles::default(),
            direct_edits: TurnFiles::default(),
        }
    }

    fn set_context_policy(&mut self, context_management: bool, collapse_trigger_percent: u64) {
        self.context_management = context_management;
        self.collapse_trigger_percent = collapse_trigger_percent;
    }

    fn set_turn_summary(&mut self, turn_summary: bool) {
        self.turn_summary = turn_summary;
    }

    fn set_edit_diff(&mut self, edit_diff: EditDiff) {
        self.edit_diff = edit_diff;
    }

    fn reset(&mut self, provider: &str, model: &str, context_window: Option<u64>) {
        self.provider.clear();
        self.provider.push_str(provider);
        self.model.clear();
        self.model.push_str(model);
        self.context_window = context_window;
        self.log_path = None;
        self.files = TurnFiles::default();
        self.direct_edits = TurnFiles::default();
    }

    fn set_context_window(&mut self, context_window: Option<u64>) {
        self.context_window = context_window;
    }

    fn set_log_path(&mut self, path: Option<PathBuf>) {
        self.log_path = path;
    }

    fn set_log_path_from_session(&mut self, session: &Session) {
        self.log_path = session
            .logger()
            .map(|log| log.session_dir().join("events.jsonl"));
    }

    fn file_rows(
        &mut self,
        source: FileChangeSource,
        files: &[FileChange],
        direct_diff: Option<&DirectEditDiff>,
        style: Style,
    ) -> Vec<String> {
        match source {
            FileChangeSource::ObservedWorktree => {
                self.files.accumulate(files);
                file_rows(files, style)
            }
            FileChangeSource::DirectEdit => {
                self.direct_edits.accumulate(files);
                let mut rows = vec![paint(style, "Direct edit".into())];
                rows.extend(file_rows(files, style));
                rows.extend(direct_diff_rows(direct_diff, self.edit_diff, style));
                rows
            }
        }
    }

    fn summary_lines(&self, summary: &TurnSummary, style: Style) -> Vec<String> {
        let mut lines = Vec::new();
        if self.turn_summary {
            lines.push(String::new());
            lines.push(paint(style, SUMMARY_HEADER.to_string()));

            let mut header = vec![
                format!("{} | {}", self.provider, self.model),
                compact_duration(summary.duration_ms),
            ];
            // The session total is cumulative active time, not wall clock:
            // it spans every turn the session kept and survives resumes.
            if summary.session_active_ms > 0 {
                header.push(format!(
                    "session {}",
                    compact_duration(summary.session_active_ms)
                ));
            }
            header.push(plural(summary.requests, "round", "rounds"));
            header.push(plural(summary.tool_calls, "tool call", "tool calls"));
            if summary.tool_failures > 0 {
                header.push(format!("{} failed", summary.tool_failures));
            }
            lines.push(paint(style, header.join(" · ")));

            let usage: &UsageSums = &summary.usage;
            let mut usage_line = LineBuilder::new(style, GRAY);
            let mut usage_any = false;
            let mut sep = |line: &mut LineBuilder| {
                if usage_any {
                    line.push(" · ");
                }
                usage_any = true;
            };
            if let Some(input) = usage.input {
                sep(&mut usage_line);
                usage_line.push("input ");
                usage_line.colored(WHITE, &compact_tokens(input));
            }
            let cache_present = usage.cache_read.is_some() || usage.cache_write.is_some();
            if cache_present {
                if let Some(input) = usage.input {
                    let read = usage.cache_read.unwrap_or(0);
                    let write = usage.cache_write.unwrap_or(0);
                    let fresh = input.saturating_sub(read.saturating_add(write));
                    sep(&mut usage_line);
                    usage_line.push("fresh ");
                    usage_line.colored(WHITE, &compact_tokens(fresh));
                }
            }
            if let Some(read) = usage.cache_read {
                sep(&mut usage_line);
                usage_line.push("cache read ");
                usage_line.colored(WHITE, &compact_tokens(read));
                if let Some(input) = usage.input {
                    usage_line.push(&format!(" ({}% hit)", hit_percent(read, input)));
                }
            }
            if let Some(output) = usage.output {
                sep(&mut usage_line);
                usage_line.push("output ");
                usage_line.colored(WHITE, &compact_tokens(output));
                if let Some(reasoning) = usage.reasoning {
                    usage_line.push(" (reasoning ");
                    usage_line.colored(WHITE, &compact_tokens(reasoning));
                    usage_line.push(")");
                }
            } else if let Some(reasoning) = usage.reasoning {
                sep(&mut usage_line);
                usage_line.push("reasoning ");
                usage_line.colored(WHITE, &compact_tokens(reasoning));
            }
            if let Some(cost) = usage.cost {
                sep(&mut usage_line);
                usage_line.push(&format_cost(cost));
            }
            if usage_any {
                lines.push(usage_line.finish());
            }

            let mut context_line = LineBuilder::new(style, GRAY);
            let mut context_any = false;
            let mut context_sep = |line: &mut LineBuilder| {
                if context_any {
                    line.push(" · ");
                }
                context_any = true;
            };
            if let Some(window) = self.context_window.filter(|&window| window > 0) {
                let percentage = (summary.peak_prompt_tokens as f64 / window as f64) * 100.0;
                context_sep(&mut context_line);
                context_line.push("context peak ");
                context_line.colored(WHITE, &compact_window(summary.peak_prompt_tokens));
                context_line.push(" / ");
                context_line.colored(WHITE, &compact_window(window));
                context_line.push(" (");
                let color = context_percentage_color(
                    percentage,
                    self.context_management,
                    self.collapse_trigger_percent,
                );
                let text = format!("{percentage:.1}%");
                if let Some(color) = color {
                    context_line.colored(color, &text);
                } else {
                    context_line.push(&text);
                }
                context_line.push(")");
            }
            if let Some(note) = &summary.context_note {
                context_sep(&mut context_line);
                context_line.push(note);
            }
            if summary.trim_count > 0 || summary.trim_segments > 0 {
                let mut trimmed_parts = Vec::new();
                if summary.trim_count > 0 {
                    trimmed_parts.push(plural(summary.trim_count, "output", "outputs"));
                }
                if summary.trim_segments > 0 {
                    trimmed_parts.push(plural(summary.trim_segments, "segment", "segments"));
                }
                context_sep(&mut context_line);
                context_line.push(&format!(
                    "trimmed {} · {} dropped",
                    trimmed_parts.join(" · "),
                    compact_bytes(summary.trim_bytes)
                ));
            }
            if context_any {
                lines.push(context_line.finish());
            }

            for line in self.files.summary_file_lines() {
                lines.push(paint(style, line));
            }
            for line in self.direct_edits.labeled_summary_file_lines("direct edits") {
                lines.push(paint(style, line));
            }
        }
        if let Some(path) = &self.log_path {
            lines.push(paint(style, format!("log {}", path.display())));
        }
        lines
    }
}

pub(crate) struct PlainDisplay {
    display: TurnDisplay,
    executions: Vec<(ExecutionId, String)>,
}

fn checkpoint_line(first_round: u64, last_round: u64, text: Option<&str>) -> String {
    match text.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => format!("checkpoint · {}", text.replace(['\r', '\n'], " ")),
        None => format!("checkpoint · rounds {first_round}–{last_round} · no summary"),
    }
}

fn collapse_line(first_round: u64, last_round: u64, path: &std::path::Path) -> String {
    format!(
        "collapsed rounds {first_round}–{last_round} · saved at {}",
        path.display()
    )
}

fn tool_result_trim_line(call_id: &str, summary: &str) -> String {
    let first_line = summary
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .replace(['\r', '\n'], " ");
    format!("trimmed · {call_id} · {first_line}")
}

impl PlainDisplay {
    pub(crate) fn new(provider: &str, model: &str, context_window: Option<u64>) -> Self {
        Self {
            display: TurnDisplay::new(provider, model, context_window),
            executions: Vec::new(),
        }
    }

    pub(crate) fn set_log_path_from_session(&mut self, session: &Session) {
        self.display.set_log_path_from_session(session);
    }

    pub(crate) fn set_turn_summary(&mut self, turn_summary: bool) {
        self.display.set_turn_summary(turn_summary);
    }

    pub(crate) fn set_edit_diff(&mut self, edit_diff: EditDiff) {
        self.display.set_edit_diff(edit_diff);
    }

    pub(crate) fn observe_outcome(&mut self, outcome: &Outcome) -> Vec<String> {
        match outcome {
            Outcome::FileChanges {
                source,
                files,
                direct_diff,
                ..
            } => self.display.file_rows(*source, files, direct_diff.as_ref(), Style::Plain),
            Outcome::Checkpoint {
                first_round,
                last_round,
                text,
            } => vec![checkpoint_line(*first_round, *last_round, text.as_deref())],
            Outcome::Collapse {
                first_round,
                last_round,
                path,
            } => vec![collapse_line(*first_round, *last_round, path)],
            Outcome::ToolResultTrim {
                call_id, summary, ..
            } => vec![tool_result_trim_line(call_id, summary)],
            Outcome::ExecutionStarted {
                execution_id,
                command,
            } => {
                self.executions.push((*execution_id, command.clone()));
                Vec::new()
            }
            Outcome::ExecutionCompleted {
                execution_id,
                result,
            } => {
                let Some(index) = self
                    .executions
                    .iter()
                    .position(|(id, _)| id == execution_id)
                else {
                    return Vec::new();
                };
                let (_, command) = self.executions.remove(index);
                let ok = result.outcome == "exited" && result.exit_code == Some(0);
                render_settled(
                    &command,
                    terminal_width(),
                    Style::Plain,
                    ok,
                    result.duration_ms,
                )
            }
            Outcome::TurnSummary(summary) => self.display.summary_lines(summary, Style::Plain),
            Outcome::RoundStatus(status) => vec![status.summary_line()],
            Outcome::TurnEnded => {
                self.display.files = TurnFiles::default();
                self.executions.clear();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// Agent-friendly display: captures only what the one-line turn
/// receipt needs and renders nothing during the turn.
#[derive(Default)]
pub(crate) struct QuietDisplay {
    duration_ms: Option<u64>,
    log_path: Option<PathBuf>,
}

impl QuietDisplay {
    /// Start a turn: the receipt must never reuse the previous
    /// turn's duration when this turn emits no summary (failed or
    /// empty answers). The log path is the session's and stays.
    pub(crate) fn begin_turn(&mut self) {
        self.duration_ms = None;
    }

    pub(crate) fn set_log_path_from_session(&mut self, session: &Session) {
        self.log_path = session
            .logger()
            .map(|log| log.session_dir().join("events.jsonl"));
    }

    pub(crate) fn observe_outcome(&mut self, outcome: &Outcome) {
        if let Outcome::TurnSummary(summary) = outcome {
            self.duration_ms = Some(summary.duration_ms);
        }
    }

    pub(crate) fn receipt_line(&self, success: bool, now: std::time::SystemTime) -> String {
        let status = if success { "completed" } else { "failed" };
        let mut line = format!(
            "gev: {status} {}",
            gev_ai::ailog::rfc3339_utc(now)
        );
        if let Some(duration_ms) = self.duration_ms {
            line.push_str(&format!(" \u{b7} {:.1}s", duration_ms as f64 / 1000.0));
        }
        if let Some(path) = &self.log_path {
            line.push_str(&format!(" \u{b7} log {}", path.display()));
        }
        line
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) committed: Vec<String>,
    pub(crate) dynamic: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TokenCounts {
    prompt: Option<u64>,
    completion: Option<u64>,
}

impl TokenCounts {
    fn from_usage(usage: &Usage) -> Option<Self> {
        if usage.prompt_tokens.is_none() && usage.completion_tokens.is_none() {
            return None;
        }
        Some(Self {
            prompt: usage.prompt_tokens,
            completion: usage.completion_tokens,
        })
    }

    fn present(self) -> bool {
        self.prompt.is_some() || self.completion.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Thinking {
    word: &'static str,
    started: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExecutionState {
    Running { started: Instant },
    Settled { ok: bool, duration_ms: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Execution {
    id: ExecutionId,
    command: String,
    state: ExecutionState,
}

pub(crate) struct LiveRenderer {
    turn: u64,
    round: u64,
    committed: Vec<String>,
    thinking: Option<Thinking>,
    executions: Vec<Execution>,
    previous_usage: Option<TokenCounts>,
    /// Live reasoning window size (profile `reasoning_lines`):
    /// 0 = thinking line only, 1..=10 = last N lines, 11 = all.
    reasoning_lines: u64,
    /// Commit completed reasoning to scrollback (profile `reasoning_keep`).
    reasoning_keep: bool,
    /// Show the turn summary block (profile `turn_summary`).
    turn_summary: bool,
    /// Inline direct-edit diff mode (profile `edit_diff`).
    edit_diff: EditDiff,
    /// Reasoning text streamed so far this round.
    reasoning: String,
    /// Output tokens summed across this turn's rounds; the stats
    /// line's ↑ figure is the running total, not one round's count.
    accumulated_completion: Option<u64>,
    context_window: Option<u64>,
    context_management: bool,
    collapse_trigger_percent: u64,
    pending_stats: Option<String>,
    /// The round-status snapshot sampled for the current round, waiting for the
    /// round header it belongs under (the batch advances the round after
    /// applying outcomes).
    pending_round_status: Option<gev_ai::session::RoundStatus>,
    finished: bool,
    display: TurnDisplay,
}

impl LiveRenderer {
    pub(crate) fn new() -> Self {
        Self {
            turn: 0,
            round: 0,
            committed: Vec::new(),
            thinking: None,
            executions: Vec::new(),
            previous_usage: None,
            reasoning_lines: 0,
            reasoning_keep: false,
            turn_summary: true,
            edit_diff: EditDiff::default(),
            reasoning: String::new(),
            accumulated_completion: None,
            context_window: None,
            context_management: true,
            collapse_trigger_percent: gev_ai::client::DEFAULT_COLLAPSE_TRIGGER_PERCENT,
            pending_stats: None,
            pending_round_status: None,
            finished: false,
            display: TurnDisplay::new("", "", None),
        }
    }

    fn set_log_path(&mut self, path: Option<PathBuf>) {
        self.display.set_log_path(path);
    }

    pub(crate) fn set_reasoning_lines(&mut self, lines: u64) {
        self.reasoning_lines = lines;
    }

    pub(crate) fn set_reasoning_keep(&mut self, keep: bool) {
        self.reasoning_keep = keep;
    }

    pub(crate) fn set_turn_summary(&mut self, turn_summary: bool) {
        self.turn_summary = turn_summary;
        self.display.set_turn_summary(turn_summary);
    }

    pub(crate) fn set_edit_diff(&mut self, edit_diff: EditDiff) {
        self.edit_diff = edit_diff;
        self.display.set_edit_diff(edit_diff);
    }

    pub(crate) fn set_context_policy(
        &mut self,
        context_management: bool,
        collapse_trigger_percent: u64,
    ) {
        self.context_management = context_management;
        self.collapse_trigger_percent = collapse_trigger_percent;
        self.display
            .set_context_policy(context_management, collapse_trigger_percent);
    }

    fn commit_executions(&mut self, now: Instant) {
        if !self.executions.is_empty() {
            let width = resolve_width(query_terminal_width());
            let lines: Vec<String> = self
                .executions
                .iter()
                .flat_map(|execution| execution_lines(execution, now, width, Style::Ansi))
                .collect();
            self.committed.extend(lines);
            self.executions.clear();
        }
    }

    pub(crate) fn round(&self) -> u64 {
        self.round
    }

    pub(crate) fn turn(&self) -> u64 {
        self.turn
    }

    pub(crate) fn start_ask(
        &mut self,
        turn: u64,
        provider: &str,
        model: &str,
        context_window: Option<u64>,
        now: Instant,
    ) {
        self.turn = turn;
        self.reasoning.clear();
        self.previous_usage = None;
        self.accumulated_completion = None;
        self.display.reset(provider, model, context_window);
        self.begin_round(1, context_window, now);
        self.committed
            .push(format!("{GRAY}{provider} | {model}{RESET}"));
    }

    pub(crate) fn begin_round(
        &mut self,
        round: u64,
        context_window: Option<u64>,
        now: Instant,
    ) {
        if self.round > 0 {
            self.close_round(now);
        }
        self.round = round;
        self.context_window = context_window;
        self.display.set_context_window(context_window);
        self.committed.push(format!(
            "{BOLD}TURN {} · ROUND {}{RESET}",
            self.turn, self.round
        ));
        // The round's timing snapshot rides in the same header block, right
        // under the round line, when one was due for it.
        if let Some(status) = self.pending_round_status.take() {
            self.committed
                .push(format!("{GRAY}{}{RESET}", status.summary_line()));
        }
        let word = THINKING_WORDS[((round.saturating_sub(1)) as usize) % THINKING_WORDS.len()];
        self.thinking = Some(Thinking { word, started: now });
    }

    pub(crate) fn push_note(&mut self, line: String) {
        self.committed.push(line);
    }

    /// Commit a round-status line whose round header is already in place (the
    /// turn's first round is opened by `start_ask`, before any outcome
    /// arrives). A snapshot held for a round that has not opened yet stays
    /// pending until `begin_round` prints it with its header.
    fn flush_round_status(&mut self) {
        if let Some(status) = self.pending_round_status.take() {
            self.committed
                .push(format!("{GRAY}{}{RESET}", status.summary_line()));
        }
    }

    pub(crate) fn apply_outcome(&mut self, outcome: &Outcome, now: Instant) {
        match outcome {
            Outcome::RoundStatus(status) => {
                // Displayed with the round header; the batch opens the round
                // after applying outcomes.
                self.pending_round_status = Some(status.clone());
            }
            Outcome::ReasoningDelta(text) => {
                if self.reasoning_keep || self.reasoning_lines > 0 {
                    self.reasoning.push_str(text);
                }
            }
            Outcome::AnswerCompleted { usage, .. } => {
                self.finish_thinking();
                self.record_usage(usage.as_ref());
            }
            Outcome::ExecutionStarted {
                execution_id,
                command,
            } => {
                self.finish_thinking();
                self.executions.push(Execution {
                    id: *execution_id,
                    command: command.clone(),
                    state: ExecutionState::Running { started: now },
                });
            }
            Outcome::ExecutionCompleted {
                execution_id,
                result,
            } => {
                if let Some(execution) = self
                    .executions
                    .iter_mut()
                    .find(|execution| execution.id == *execution_id)
                {
                    let ok = result.outcome == "exited" && result.exit_code == Some(0);
                    execution.state = ExecutionState::Settled {
                        ok,
                        duration_ms: result.duration_ms,
                    };
                }
            }
            Outcome::FileChanges {
                source,
                files,
                direct_diff,
                ..
            } => {
                self.commit_executions(now);
                let rows = self
                    .display
                    .file_rows(*source, files, direct_diff.as_ref(), Style::Ansi);
                self.committed.extend(rows);
            }
            Outcome::Checkpoint {
                first_round,
                last_round,
                text,
            } => {
                self.close_round(now);
                self.committed.push(format!(
                    "{GRAY}{}{RESET}",
                    checkpoint_line(*first_round, *last_round, text.as_deref())
                ));
            }
            Outcome::Collapse {
                first_round,
                last_round,
                path,
            } => {
                self.close_round(now);
                self.committed.push(format!(
                    "{GRAY}{}{RESET}",
                    collapse_line(*first_round, *last_round, path)
                ));
            }
            Outcome::ToolResultTrim {
                call_id, summary, ..
            } => {
                self.close_round(now);
                self.committed.push(format!(
                    "{GRAY}{}{RESET}",
                    tool_result_trim_line(call_id, summary)
                ));
            }
            Outcome::TurnSummary(summary) => {
                self.close_round(now);
                let lines = self.display.summary_lines(summary, Style::Ansi);
                self.committed.extend(lines);
            }
            Outcome::Notice(_) | Outcome::Disconnected => self.finish_thinking(),
            Outcome::TurnEnded => self.close_round(now),
            _ => {}
        }
    }

    pub(crate) fn finish(&mut self, now: Instant) {
        if !self.finished {
            if self.round > 0 {
                self.close_round(now);
            }
            self.finished = true;
        }
    }

    pub(crate) fn frame(&self, now: Instant, terminal_width: Option<usize>) -> Frame {
        let width = resolve_width(terminal_width);
        let mut dynamic = Vec::new();
        if self.reasoning_lines > 0 && !self.reasoning.is_empty() {
            for line in reasoning_window(&self.reasoning, width, self.reasoning_lines) {
                dynamic.push(format!("{GRAY}{line}{RESET}"));
            }
        } else if let Some(thinking) = &self.thinking {
            let ticks = now
                .saturating_duration_since(thinking.started)
                .as_millis()
                / TICK.as_millis();
            let dots = 1 + (ticks % 3) as usize;
            let prefix = format!("{GRAY}{}{}", thinking.word, ".".repeat(dots));
            dynamic.push(clip_dynamic(&prefix, RESET, width));
        } else {
            for execution in &self.executions {
                dynamic.extend(dynamic_execution_lines(execution, now, width, Style::Ansi));
            }
        }
        Frame {
            committed: self.committed.clone(),
            dynamic,
        }
    }

    fn finish_thinking(&mut self) {
        let reasoning = std::mem::take(&mut self.reasoning);
        let thinking = self.thinking.take();
        if self.reasoning_keep && !reasoning.is_empty() {
            let width = resolve_width(query_terminal_width());
            for line in reasoning_lines(&reasoning, width) {
                self.committed.push(format!("{GRAY}{line}{RESET}"));
            }
        } else if let Some(thinking) = thinking {
            // The reasoning window collapses with the thinking line;
            // scrollback keeps the one committed line, not the stream.
            self.committed
                .push(format!("{GRAY}{}...{RESET}", thinking.word));
        }
    }

    fn record_usage(&mut self, usage: Option<&Usage>) {
        let current = usage.and_then(TokenCounts::from_usage).map(|counts| {
            // Prompt stays this round's size; completion accumulates
            // across the turn so ↑ reads as total output so far.
            let completion = counts.completion.map(|round| {
                let total = self
                    .accumulated_completion
                    .unwrap_or(0)
                    .saturating_add(round);
                self.accumulated_completion = Some(total);
                total
            });
            TokenCounts {
                prompt: counts.prompt,
                completion,
            }
        });
        self.pending_stats = current.and_then(|current| {
            let line = stats_line(
                self.round,
                self.previous_usage,
                current,
                self.context_window,
                self.context_management,
                self.collapse_trigger_percent,
            );
            self.previous_usage = Some(current);
            line
        });
        if current.is_none() {
            self.previous_usage = None;
        }
    }

    fn close_round(&mut self, now: Instant) {
        self.finish_thinking();
        self.commit_executions(now);
        if let Some(stats) = self.pending_stats.take() {
            self.committed.push(stats);
        }
    }
}

fn execution_lines(execution: &Execution, now: Instant, width: usize, style: Style) -> Vec<String> {
    match execution.state {
        ExecutionState::Running { started } => {
            let seconds = now.saturating_duration_since(started).as_secs_f64();
            render_running_full(&execution.command, width, style, seconds)
        }
        ExecutionState::Settled { ok, duration_ms } => {
            render_settled(&execution.command, width, style, ok, duration_ms)
        }
    }
}

fn dynamic_execution_lines(
    execution: &Execution,
    now: Instant,
    width: usize,
    style: Style,
) -> Vec<String> {
    match execution.state {
        ExecutionState::Running { started } => {
            let seconds = now.saturating_duration_since(started).as_secs_f64();
            render_running(&execution.command, width, style, seconds)
        }
        ExecutionState::Settled { ok, duration_ms } => {
            render_settled(&execution.command, width, style, ok, duration_ms)
        }
    }
}

// ---- ANSI-aware dynamic-line width handling ------------------------------

/// Index just past the escape sequence starting at `start`
/// (chars[start] is ESC). A lone trailing ESC consumes itself.
fn ansi_sequence_len(chars: &[char], start: usize) -> usize {
    let mut index = start + 1;
    if index >= chars.len() {
        return start + 1;
    }
    match chars[index] {
        '[' => {
            index += 1;
            while index < chars.len() {
                let ch = chars[index];
                index += 1;
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
            index
        }
        ']' => {
            index += 1;
            while index < chars.len() {
                let ch = chars[index];
                if ch == '\x07' {
                    index += 1;
                    break;
                }
                if ch == '\x1b' && index + 1 < chars.len() && chars[index + 1] == '\\' {
                    index += 2;
                    break;
                }
                index += 1;
            }
            index
        }
        _ => index + 1,
    }
}

fn visible_width(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut width = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\x1b' {
            index = ansi_sequence_len(&chars, index);
        } else {
            width += 1;
            index += 1;
        }
    }
    width
}

fn take_visible(text: &str, max_visible: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut kept = String::new();
    let mut visible = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\x1b' {
            let end = ansi_sequence_len(&chars, index);
            for ch in &chars[index..end] {
                kept.push(*ch);
            }
            index = end;
            continue;
        }
        if visible == max_visible {
            break;
        }
        kept.push(chars[index]);
        visible += 1;
        index += 1;
    }
    kept
}

pub(crate) fn clip_dynamic(prefix: &str, suffix: &str, width: usize) -> String {
    let width = resolve_width(Some(width));
    let prefix_width = visible_width(prefix);
    let suffix_width = visible_width(suffix);
    if prefix_width.saturating_add(suffix_width) <= width {
        return format!("{prefix}{suffix}");
    }
    let available = width.saturating_sub(suffix_width);
    if available == 0 {
        let kept = take_visible(suffix, width.saturating_sub(1));
        return format!("{kept}…{RESET}");
    }
    let kept_prefix = take_visible(prefix, available.saturating_sub(1));
    format!("{kept_prefix}…{suffix}")
}

fn resolve_width(terminal_width: Option<usize>) -> usize {
    terminal_width
        .filter(|&width| width > 0)
        .unwrap_or(FALLBACK_WIDTH)
}

/// Current terminal width in columns, falling back to 80 when stderr is
/// not a terminal (or the width cannot be queried).
pub(crate) fn terminal_width() -> usize {
    resolve_width(query_terminal_width())
}

fn compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let value = tokens as f64 / 1_000_000.0;
        let text = format!("{value:.1}");
        format!("{}M", text.strip_suffix(".0").unwrap_or(&text))
    } else if tokens >= 1_000 {
        let value = tokens as f64 / 1_000.0;
        let text = format!("{value:.1}");
        format!("{}k", text.strip_suffix(".0").unwrap_or(&text))
    } else {
        tokens.to_string()
    }
}

fn compact_window(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        let value = tokens as f64 / 1_000.0;
        let text = format!("{value:.1}");
        format!("{}k", text.strip_suffix(".0").unwrap_or(&text))
    } else {
        tokens.to_string()
    }
}

fn context_percentage_color(
    percentage: f64,
    context_management: bool,
    collapse_trigger_percent: u64,
) -> Option<&'static str> {
    if !context_management {
        return None;
    }
    let trigger = collapse_trigger_percent as f64;
    let headroom = trigger - percentage;
    if headroom <= trigger * 0.2 {
        Some(RED)
    } else if headroom <= trigger * 0.5 {
        Some(YELLOW)
    } else {
        Some(GREEN)
    }
}

/// Strip terminal control sequences and control characters from
/// streamed reasoning text before it reaches the dynamic frame:
/// provider text must not move the cursor, repaint, or break the
/// redraw accounting. Newlines and tabs survive (tabs expand in
/// the window); everything else below space, DEL, and C1 controls
/// are dropped, as are whole ANSI escape sequences.
fn sanitize_reasoning(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\x1b' {
            index = ansi_sequence_len(&chars, index);
            continue;
        }
        if ch == '\n' || ch == '\t' {
            out.push(ch);
        } else if !ch.is_control() {
            out.push(ch);
        }
        index += 1;
    }
    out
}

fn wrap_reasoning_paragraph(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut rest = text.to_string();
    loop {
        let mut acc = 0usize;
        let mut cut = rest.len();
        let mut last_space = None;
        for (i, ch) in rest.char_indices() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if acc + w > width {
                cut = i;
                break;
            }
            acc += w;
            if ch == ' ' {
                last_space = Some(i);
            }
        }
        if cut == rest.len() {
            out.push(rest);
            break;
        }
        if cut == 0 {
            let ch = rest.chars().next().unwrap();
            let end = ch.len_utf8();
            out.push(rest[..end].to_string());
            rest = rest[end..].to_string();
            if rest.is_empty() {
                break;
            }
            continue;
        }
        let (head, tail) = match last_space.filter(|&sp| sp > 0 && sp < cut) {
            Some(sp) => (rest[..sp].to_string(), rest[sp + 1..].to_string()),
            None => (rest[..cut].to_string(), rest[cut..].to_string()),
        };
        out.push(head);
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
    out
}

/// Reflowed reasoning lines: paragraphs separated by one blank line,
/// wrapped to the terminal width in display cells (wide CJK/emoji count 2).
fn reasoning_lines(text: &str, width: usize) -> Vec<String> {
    let width = resolve_width(Some(width)).max(1);
    let text = sanitize_reasoning(text);
    let paragraphs = reasoning_paragraphs(&text);
    if paragraphs.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        let expanded = paragraph.replace('\t', "    ");
        lines.extend(wrap_reasoning_paragraph(&expanded, width));
    }
    lines
}

/// The visible reasoning window: reflowed lines keeping only the last
/// `cap` lines (cap 11 keeps everything). New lines shift the window up.
fn reasoning_window(text: &str, width: usize, cap: u64) -> Vec<String> {
    let mut lines = reasoning_lines(text, width);
    if cap < 11 && lines.len() > cap as usize {
        lines.drain(..lines.len() - cap as usize);
    }
    lines
}

/// Growth as an absolute token change against the previous round:
/// a percentage hides bursts behind a large base (a 5k tool result
/// on a 30k system prompt reads as a mild 17%). Yellow at +5k or
/// more; decreases (collapse, trim) show in green. For ↑ the total
/// is the turn's accumulated output, so the delta is this round's
/// output.
fn delta_part(arrow: &str, current: Option<u64>, previous: Option<u64>) -> String {
    let tokens = current.map(compact_tokens).unwrap_or_else(|| "?".to_string());
    let (Some(current), Some(previous)) = (current, previous) else {
        return format!("[{arrow}{WHITE}{tokens}{GRAY}]");
    };
    let delta = current as i64 - previous as i64;
    let sign = if delta < 0 { "-" } else { "+" };
    let color = if delta >= 5_000 { YELLOW } else { GREEN };
    format!(
        "[{arrow}{WHITE}{tokens}{GRAY}|{color}{sign}{}{GRAY}]",
        compact_tokens(delta.unsigned_abs())
    )
}

fn context_part(
    prompt: u64,
    window: u64,
    context_management: bool,
    collapse_trigger_percent: u64,
) -> Option<String> {
    if window == 0 {
        return None;
    }
    let percentage = (prompt as f64 / window as f64) * 100.0;
    let shown = (percentage * 10.0).round() / 10.0;
    let percentage_text = match context_percentage_color(
        percentage,
        context_management,
        collapse_trigger_percent,
    ) {
        Some(color) => format!("{color}{shown:.1}%{GRAY}"),
        None => format!("{shown:.1}%"),
    };
    Some(format!(
        " · [{percentage_text}/{WHITE}{}{GRAY}]",
        compact_window(window)
    ))
}

fn stats_line(
    round: u64,
    previous: Option<TokenCounts>,
    current: TokenCounts,
    context_window: Option<u64>,
    context_management: bool,
    collapse_trigger_percent: u64,
) -> Option<String> {
    if !current.present() {
        return None;
    }
    let (previous_prompt, previous_completion) = previous
        .map(|counts| (counts.prompt, counts.completion))
        .unwrap_or((None, None));
    let mut line = if round <= 1 {
        format!(
            "{GRAY}[↓{WHITE}{}{GRAY}]·[↑{WHITE}{}{GRAY}]",
            current.prompt.map(compact_tokens).unwrap_or_else(|| "?".to_string()),
            current
                .completion
                .map(compact_tokens)
                .unwrap_or_else(|| "?".to_string())
        )
    } else {
        format!(
            "{GRAY}{}·{}",
            delta_part("↓", current.prompt, previous_prompt),
            delta_part("↑", current.completion, previous_completion)
        )
    };
    if let (Some(prompt), Some(window)) = (current.prompt, context_window) {
        if let Some(part) = context_part(
            prompt,
            window,
            context_management,
            collapse_trigger_percent,
        ) {
            line.push_str(&part);
        }
    }
    line.push_str(RESET);
    Some(line)
}

// ---- Thin terminal writer ------------------------------------------------

#[cfg(windows)]
struct VtGuard {
    handle: isize,
    original: u32,
    changed: bool,
}

#[cfg(windows)]
impl Drop for VtGuard {
    fn drop(&mut self) {
        if self.changed {
            use windows_sys::Win32::System::Console::SetConsoleMode;
            // SAFETY: handle is the borrowed STD_ERROR_HANDLE saved at entry.
            unsafe {
                SetConsoleMode(self.handle as _, self.original);
            }
        }
    }
}

#[cfg(not(windows))]
struct VtGuard;

fn enable_vt() -> Option<VtGuard> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            STD_ERROR_HANDLE,
        };
        let mut mode = 0;
        // SAFETY: the standard error handle is borrowed and mode is writable.
        let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        if handle.is_null() || unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            return None;
        }
        let changed = mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING == 0;
        if changed
            && unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) } == 0
        {
            return None;
        }
        Some(VtGuard {
            handle: handle as isize,
            original: mode,
            changed,
        })
    }
    #[cfg(not(windows))]
    {
        Some(VtGuard)
    }
}

#[cfg(windows)]
fn query_terminal_width() -> Option<usize> {
    use windows_sys::Win32::System::Console::{
        GetConsoleScreenBufferInfo, GetStdHandle, CONSOLE_SCREEN_BUFFER_INFO, STD_ERROR_HANDLE,
    };
    let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if handle.is_null() {
        return None;
    }
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: handle is the borrowed stderr handle and info is writable.
    if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
        return None;
    }
    let width = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    (width > 0).then_some(width as usize)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn query_terminal_width() -> Option<usize> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: STDERR_FILENO is valid and size is writable for TIOCGWINSZ.
    let result = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut size) };
    (result == 0 && size.ws_col > 0).then_some(size.ws_col as usize)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn query_terminal_width() -> Option<usize> {
    None
}

struct LiveShared {
    renderer: LiveRenderer,
    writer: File,
    active: bool,
    printed_committed: usize,
    dynamic_lines: usize,
    vt: Option<VtGuard>,
}

impl LiveShared {
    fn redraw(&mut self, now: Instant) {
        if !self.active {
            return;
        }
        let frame = self
            .renderer
            .frame(now, query_terminal_width());
        let mut out = String::new();
        if self.dynamic_lines > 0 {
            out.push_str(&format!("\r\x1b[{}A", self.dynamic_lines));
        }
        out.push_str("\x1b[J");
        for line in frame.committed.iter().skip(self.printed_committed) {
            out.push_str("\r\x1b[2K");
            out.push_str(line);
            out.push('\n');
        }
        for line in &frame.dynamic {
            out.push_str("\r\x1b[2K");
            out.push_str(line);
            out.push('\n');
        }
        self.printed_committed = frame.committed.len();
        self.dynamic_lines = frame.dynamic.len();
        let _ = self.writer.write_all(out.as_bytes());
        let _ = self.writer.flush();
    }

    fn note(&mut self, text: &str) {
        if !self.active {
            let _ = self.writer.write_all(text.as_bytes());
            let _ = self.writer.flush();
            return;
        }
        let trimmed = text.strip_suffix('\n').unwrap_or(text);
        for line in trimmed.split('\n') {
            self.renderer.push_note(line.to_string());
        }
        self.redraw(Instant::now());
    }
}

pub(crate) struct LiveWriter {
    shared: Arc<Mutex<LiveShared>>,
}

impl Write for LiveWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.shared
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .note(&text);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Ticker {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

pub(crate) struct Live {
    shared: Arc<Mutex<LiveShared>>,
    ticker: Option<Ticker>,
}

impl Live {
    pub(crate) fn start() -> Option<Self> {
        use std::io::IsTerminal;
        if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty())
            || !std::io::stderr().is_terminal()
        {
            return None;
        }
        let vt = enable_vt()?;
        let writer = crate::diagnostics::duplicate().ok()?;
        let shared = Arc::new(Mutex::new(LiveShared {
            renderer: LiveRenderer::new(),
            writer,
            active: true,
            printed_committed: 0,
            dynamic_lines: 0,
            vt: Some(vt),
        }));
        let (stop, rx) = mpsc::channel();
        let ticker_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("embedded-live".into())
            .spawn(move || loop {
                match rx.recv_timeout(TICK) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let mut shared = ticker_shared
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        if !shared.active {
                            break;
                        }
                        shared.redraw(Instant::now());
                    }
                }
            })
            .ok()?;
        Some(Self {
            shared,
            ticker: Some(Ticker { stop, thread }),
        })
    }

    pub(crate) fn writer(&self) -> LiveWriter {
        LiveWriter {
            shared: self.shared.clone(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, LiveShared> {
        self.shared.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn ask_started(
        &self,
        turn: u64,
        provider: &str,
        model: &str,
        context_window: Option<u64>,
        reasoning_lines: u64,
        reasoning_keep: bool,
        turn_summary: bool,
        edit_diff: EditDiff,
        context_management: bool,
        collapse_trigger_percent: u64,
    ) {
        let now = Instant::now();
        let mut shared = self.lock();
        shared.renderer.set_reasoning_lines(reasoning_lines);
        shared.renderer.set_reasoning_keep(reasoning_keep);
        shared.renderer.set_turn_summary(turn_summary);
        shared.renderer.set_edit_diff(edit_diff);
        shared
            .renderer
            .set_context_policy(context_management, collapse_trigger_percent);
        shared
            .renderer
            .start_ask(turn, provider, model, context_window, now);
        shared.redraw(now);
    }

    pub(crate) fn apply_batch(&self, batch: &[Outcome], session: &Session) {
        let now = Instant::now();
        let mut shared = self.lock();
        if !shared.active {
            return;
        }
        shared
            .renderer
            .set_log_path(session.logger().map(|log| log.session_dir().join("events.jsonl")));
        for outcome in batch {
            shared.renderer.apply_outcome(outcome, now);
        }
        let ordinal = session.request_ordinal();
        while shared.renderer.turn() > 0 && ordinal > shared.renderer.round() {
            let next = shared.renderer.round() + 1;
            let context_window = session.config().and_then(|cfg| cfg.context_window);
            shared.renderer.begin_round(next, context_window, now);
        }
        shared.renderer.flush_round_status();
        shared.redraw(now);
    }

    pub(crate) fn finish(mut self) {
        if let Some(ticker) = self.ticker.take() {
            let _ = ticker.stop.send(());
            let _ = ticker.thread.join();
        }
        let now = Instant::now();
        let mut shared = self.lock();
        if shared.active {
            shared.renderer.finish(now);
            shared.redraw(now);
            shared.active = false;
            shared.vt.take();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(ticker) = self.ticker.take() {
            let _ = ticker.stop.send(());
            let _ = ticker.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gev_ai::session::{AnswerDisposition, ExecResultSummary, RoundStatus};

    const HEREDOC_GRAY_FOR_TEST: &str = "\x1b[90m";

    fn usage(prompt: u64, completion: u64) -> Usage {
        Usage {
            prompt_tokens: Some(prompt),
            completion_tokens: Some(completion),
            cost: None,
            raw: None,
        }
    }

    fn summary(outcome: &str, exit_code: Option<i32>, duration_ms: u64) -> ExecResultSummary {
        ExecResultSummary {
            outcome: outcome.to_string(),
            exit_code,
            signal: None,
            reason: None,
            duration_ms,
            timeout_clamped: false,
            cleanup: "complete".to_string(),
            cleanup_reason: None,
            raw_bytes_observed: 0,
            sanitised_bytes_produced: 0,
            retained_bytes: 0,
            omitted_bytes: 0,
            sanitised_lines_produced: 0,
            retained_lines: 0,
            omitted_lines: 0,
            capture: "none".to_string(),
            cleanup_failure: None,
            stream: None,
        }
    }

    fn started(id: u64, command: &str) -> Outcome {
        Outcome::ExecutionStarted {
            execution_id: ExecutionId(id),
            command: command.to_string(),
        }
    }

    fn completed(id: u64, outcome: &str, exit: Option<i32>, duration_ms: u64) -> Outcome {
        Outcome::ExecutionCompleted {
            execution_id: ExecutionId(id),
            result: summary(outcome, exit, duration_ms),
        }
    }

    fn answered(usage: Option<Usage>) -> Outcome {
        Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::ToolBatch,
        }
    }

    fn strip_ansi(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut index = 0;
        while index < chars.len() {
            if chars[index] == '\x1b' {
                index = ansi_sequence_len(&chars, index);
            } else {
                out.push(chars[index]);
                index += 1;
            }
        }
        out
    }

    #[test]
    fn context_percentage_colours_are_exact_at_headroom_boundaries() {
        // Trigger 50: yellow when headroom <= 25 points (current >= 25%),
        // red when headroom <= 10 points (current >= 40%).
        assert_eq!(context_percentage_color(24.9, true, 50), Some(GREEN));
        assert_eq!(context_percentage_color(25.0, true, 50), Some(YELLOW));
        assert_eq!(context_percentage_color(39.9, true, 50), Some(YELLOW));
        assert_eq!(context_percentage_color(40.0, true, 50), Some(RED));
        assert_eq!(context_percentage_color(40.0, false, 50), None);
        assert_eq!(context_percentage_color(10.0, true, 80), Some(GREEN));
        assert_eq!(context_percentage_color(40.0, true, 80), Some(YELLOW));
        assert_eq!(context_percentage_color(64.0, true, 80), Some(RED));
        assert!(context_part(40, 0, true, 50).is_none());
        let unmanaged = context_part(64_000, 128_000, false, 50).unwrap();
        assert!(!unmanaged.contains(GREEN));
        assert!(!unmanaged.contains(YELLOW));
        assert!(!unmanaged.contains(RED));
    }

    #[test]
    fn quiet_receipt_carries_status_timestamp_duration_and_log() {
        let mut quiet = QuietDisplay::default();
        quiet.duration_ms = Some(12_340);
        quiet.log_path = Some(PathBuf::from("/tmp/sessions/x/events.jsonl"));
        let now = std::time::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
        assert_eq!(
            quiet.receipt_line(true, now),
            "gev: completed 2026-01-01T00:00:00.000Z \u{b7} 12.3s \u{b7} log /tmp/sessions/x/events.jsonl"
        );
        assert!(quiet.receipt_line(false, now).starts_with("gev: failed "));
        // A later turn with no summary must not reuse this duration.
        quiet.begin_turn();
        let line = quiet.receipt_line(false, now);
        assert!(!line.contains("12.3s"), "{line}");
        assert!(line.contains("log /tmp/sessions/x/events.jsonl"), "{line}");
    }

    #[test]
    fn started_execution_produces_a_ticking_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(7, "cargo test --lib"), start);
        let early = renderer.frame(start + Duration::from_millis(200), None);
        assert_eq!(strip_ansi(&early.dynamic[0]), "$ cargo test --lib · 0.2s");
        assert!(early.dynamic[0].contains("\x1b[95mcargo\x1b[0m"));
        assert!(early.dynamic[0].contains("\x1b[96m--lib\x1b[0m"));
        let later = renderer.frame(start + Duration::from_millis(1700), None);
        assert_eq!(strip_ansi(&later.dynamic[0]), "$ cargo test --lib · 1.7s");
    }

    #[test]
    fn parallel_batch_lines_flip_independently_as_completions_arrive_out_of_order() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, "first command"), start);
        renderer.apply_outcome(&started(2, "second command"), start);

        renderer.apply_outcome(
            &completed(2, "exited", Some(0), 1234),
            start + Duration::from_millis(1500),
        );
        let partial = renderer.frame(start + Duration::from_millis(2000), None);
        assert_eq!(strip_ansi(&partial.dynamic[0]), "$ first command · 2.0s");
        assert_eq!(strip_ansi(&partial.dynamic[1]), "$ second command ✓ · 1.2s");
        assert!(partial.dynamic[1].contains(&format!("{GREEN}✓{RESET}")));

        renderer.apply_outcome(
            &completed(1, "exited", Some(9), 500),
            start + Duration::from_millis(2100),
        );
        let done = renderer.frame(start + Duration::from_millis(5000), None);
        assert_eq!(strip_ansi(&done.dynamic[0]), "$ first command ✗ · 0.5s");
        assert!(done.dynamic[0].contains(&format!("{RED}✗{RESET}")));
        assert_eq!(strip_ansi(&done.dynamic[1]), "$ second command ✓ · 1.2s");
    }

    #[test]
    fn settled_line_carries_outcome_measured_duration_not_local_clock() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, "slow measured"), start);
        renderer.apply_outcome(
            &completed(1, "exited", Some(0), 4200),
            start + Duration::from_millis(250),
        );
        let frame = renderer.frame(start + Duration::from_millis(9000), None);
        assert_eq!(strip_ansi(&frame.dynamic[0]), "$ slow measured ✓ · 4.2s");
        assert!(frame.dynamic[0].contains(&format!("{GREEN}✓{RESET}")));
        assert!(frame.dynamic[0].ends_with(&format!(" · 4.2s{RESET}")));
    }

    #[test]
    fn reasoning_window_shifts_up_and_caps() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.set_reasoning_lines(5);
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(
            &Outcome::ReasoningDelta("line1\n\nline2\n\nline3\n".into()),
            start,
        );
        let frame = renderer.frame(start, Some(80));
        assert_eq!(
            frame.dynamic,
            vec![
                format!("{GRAY}line1{RESET}"),
                format!("{GRAY}{RESET}"),
                format!("{GRAY}line2{RESET}"),
                format!("{GRAY}{RESET}"),
                format!("{GRAY}line3{RESET}"),
            ]
        );
        renderer.apply_outcome(&Outcome::ReasoningDelta("\n\nline4".into()), start);
        let frame = renderer.frame(start, Some(80));
        assert_eq!(
            frame.dynamic,
            vec![
                format!("{GRAY}line2{RESET}"),
                format!("{GRAY}{RESET}"),
                format!("{GRAY}line3{RESET}"),
                format!("{GRAY}{RESET}"),
                format!("{GRAY}line4{RESET}"),
            ]
        );
        // The window collapses when the answer completes; scrollback
        // keeps only the committed thinking line.
        renderer.apply_outcome(&answered(Some(usage(100, 10))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, Some(80));
        assert!(frame.dynamic.is_empty());
        assert!(frame.committed.iter().all(|line| !line.contains("line4")));
        assert!(frame
            .committed
            .iter()
            .any(|line| line.contains("thinking...") || line.contains("pondering...") || line.contains("...")));
    }

    #[test]
    fn reasoning_window_wraps_and_uncapped_shows_all() {
        assert_eq!(
            reasoning_window("abcdefghij", 4, 11),
            vec!["abcd", "efgh", "ij"]
        );
        assert_eq!(reasoning_window("abcdefghij", 4, 2), vec!["efgh", "ij"]);
        let many = (1..=15)
            .map(|n| format!("l{n}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(reasoning_window(&many, 80, 11).len(), 29);
        assert_eq!(reasoning_window(&many, 80, 10).len(), 10);
    }

    #[test]
    fn reasoning_window_reflows_newline_per_token_provider_shape() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.set_reasoning_lines(11);
        renderer.start_ask(1, "Provider", "model", None, start);
        for token in ["Let\n", "me\n", "think.\n", "\n", "Next\n", "paragraph"] {
            renderer.apply_outcome(&Outcome::ReasoningDelta(token.into()), start);
        }
        let frame = renderer.frame(start, Some(80));
        assert_eq!(
            frame.dynamic,
            vec![
                format!("{GRAY}Let me think.{RESET}"),
                format!("{GRAY}{RESET}"),
                format!("{GRAY}Next paragraph{RESET}"),
            ]
        );
    }

    #[test]
    fn reasoning_keep_commits_reflowed_reasoning_instead_of_thinking_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.set_reasoning_keep(true);
        renderer.start_ask(1, "Provider", "model", None, start);
        for token in ["Let\n", "me\n", "think.\n", "\n", "Next\n", "paragraph"] {
            renderer.apply_outcome(&Outcome::ReasoningDelta(token.into()), start);
        }
        renderer.apply_outcome(&answered(None), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, Some(80));
        assert_eq!(
            frame.committed.iter().filter(|line| line.contains("Let me think.")).count(),
            1
        );
        assert!(frame.committed.iter().any(|line| line == &format!("{GRAY}Let me think.{RESET}")));
        assert!(frame.committed.iter().any(|line| line == &format!("{GRAY}Next paragraph{RESET}")));
        assert!(frame.committed.iter().all(|line| !line.contains("thinking...")));
    }

    #[test]
    fn reasoning_window_wraps_by_display_cells_and_sanitises() {
        // Ten wide chars at width 10 wrap to two 5-char lines, not
        // one 20-cell line the terminal would wrap itself.
        let wide = "界".repeat(10);
        assert_eq!(
            reasoning_window(&wide, 10, 11),
            vec!["界".repeat(5), "界".repeat(5)]
        );
        // Escape sequences and controls never reach the frame.
        let hostile = "\x1b[2J\x1b[31mred\x07\x1b]8;;http://x\x07link\x1b]8;;\x07 done";
        let lines = reasoning_window(hostile, 80, 11);
        assert_eq!(lines, vec!["redlink done".to_string()]);
        assert!(lines.iter().all(|line| !line.contains('\x1b')));
        // A lone trailing ESC (mid-stream chunk boundary) must not
        // hang the sanitiser.
        assert_eq!(reasoning_window("ab\x1b", 80, 11), vec!["ab".to_string()]);
        assert_eq!(reasoning_window("\x1b", 80, 11), vec![String::new()]);
    }

    #[test]
    fn reasoning_off_keeps_thinking_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&Outcome::ReasoningDelta("secret\n".into()), start);
        let frame = renderer.frame(start, Some(80));
        assert_eq!(frame.dynamic.len(), 1);
        assert!(!frame.dynamic[0].contains("secret"));
    }

    #[test]
    fn stats_line_compacts_tokens_and_round_one_has_no_percentage() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(17_000, 6_200))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("round-one stats line");
        assert_eq!(
            stats,
            &format!("{GRAY}[↓{WHITE}17k{GRAY}]·[↑{WHITE}6.2k{GRAY}]{RESET}")
        );
        assert!(!stats.contains('%'));
        assert_eq!(compact_tokens(17_000), "17k");
        assert_eq!(compact_tokens(6_200), "6.2k");
    }

    #[test]
    fn stats_line_shows_round_over_round_bump_and_threshold_colours() {
        let previous = TokenCounts {
            prompt: Some(10_000),
            completion: Some(5_000),
        };
        let current = TokenCounts {
            prompt: Some(11_000),
            completion: Some(5_450),
        };
        let line = stats_line(2, Some(previous), current, None, true, 50).expect("stats");
        assert_eq!(
            line,
            format!(
                "{GRAY}[↓{WHITE}11k{GRAY}|{GREEN}+1k{GRAY}]·[↑{WHITE}5.5k{GRAY}|{GREEN}+450{GRAY}]{RESET}"
            )
        );

        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(10_000, 5_000))), start);
        renderer.begin_round(2, None, start);
        renderer.apply_outcome(&answered(Some(usage(11_000, 450))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains("11k") && line.contains("|"))
            .expect("round-two stats line");
        assert!(stats.contains("+1k"));
        assert!(stats.contains("+450"));
        assert!(!stats.contains(YELLOW));
        assert!(stats.contains(GREEN));
    }

    #[test]
    fn delta_part_shows_absolute_growth_and_decreases() {
        assert_eq!(
            delta_part("↓", Some(35_000), Some(30_000)),
            format!("[↓{WHITE}35k{GRAY}|{YELLOW}+5k{GRAY}]")
        );
        assert_eq!(
            delta_part("↓", Some(34_900), Some(30_000)),
            format!("[↓{WHITE}34.9k{GRAY}|{GREEN}+4.9k{GRAY}]")
        );
        assert_eq!(
            delta_part("↓", Some(20_000), Some(35_000)),
            format!("[↓{WHITE}20k{GRAY}|{GREEN}-15k{GRAY}]")
        );
        assert_eq!(
            delta_part("↓", Some(20_000), None),
            format!("[↓{WHITE}20k{GRAY}]")
        );
        assert_eq!(
            delta_part("↓", None, Some(20_000)),
            format!("[↓{WHITE}?{GRAY}]")
        );
    }

    #[test]
    fn stats_line_shows_context_usage_when_window_is_known() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", Some(1_000_000), start);
        renderer.apply_outcome(&answered(Some(usage(72_000, 6_200))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("stats line");
        assert_eq!(
            stats,
            &format!(
                "{GRAY}[↓{WHITE}72k{GRAY}]·[↑{WHITE}6.2k{GRAY}] · [{GREEN}7.2%{GRAY}/{WHITE}1.0M{GRAY}]{RESET}"
            )
        );
        assert_eq!(compact_window(1_000_000), "1.0M");
        assert_eq!(compact_window(128_000), "128k");

        let at_red = stats_line(
            1,
            None,
            TokenCounts {
                prompt: Some(51_200),
                completion: Some(1),
            },
            Some(128_000),
            true,
            50,
        )
        .expect("threshold stats");
        assert_eq!(
            at_red,
            format!(
                "{GRAY}[↓{WHITE}51.2k{GRAY}]·[↑{WHITE}1{GRAY}] · [{RED}40.0%{GRAY}/{WHITE}128k{GRAY}]{RESET}"
            )
        );
    }

    #[test]
    fn stats_line_omits_context_when_window_is_unknown() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(17_000, 6_200))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("stats line");
        assert_eq!(
            stats,
            &format!("{GRAY}[↓{WHITE}17k{GRAY}]·[↑{WHITE}6.2k{GRAY}]{RESET}")
        );
        assert!(!stats.contains(" · ["));
    }

    #[test]
    fn stats_line_uses_the_window_in_effect_for_each_round() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model-a", Some(128_000), start);
        renderer.apply_outcome(&answered(Some(usage(9_216, 1_000))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        renderer.begin_round(2, Some(64_000), start);
        renderer.apply_outcome(&answered(Some(usage(9_216, 1_000))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        let round_one = frame
            .committed
            .iter()
            .find(|line| line.contains("9.2k") && line.contains("[↑"))
            .expect("round-one stats");
        assert_eq!(
            round_one,
            &format!(
                "{GRAY}[↓{WHITE}9.2k{GRAY}]·[↑{WHITE}1k{GRAY}] · [{GREEN}7.2%{GRAY}/{WHITE}128k{GRAY}]{RESET}"
            )
        );
        let round_two = frame
            .committed
            .iter()
            .find(|line| line.contains("9.2k") && line.contains("|"))
            .expect("round-two stats");
        assert_eq!(
            round_two,
            &format!(
                "{GRAY}[↓{WHITE}9.2k{GRAY}|{GREEN}+0{GRAY}]·[↑{WHITE}2k{GRAY}|{GREEN}+1k{GRAY}] · [{GREEN}14.4%{GRAY}/{WHITE}64k{GRAY}]{RESET}"
            )
        );
    }

    #[test]
    fn long_dynamic_execution_line_fits_with_ellipsis_and_suffix_intact() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        let command = format!("echo {}", "x".repeat(240));
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, &command), start);
        let frame = renderer.frame(start + Duration::from_millis(200), Some(40));
        let running = &frame.dynamic[0];
        assert_eq!(visible_width(running), 40);
        assert!(running.contains('…'));
        assert!(running.ends_with(&format!(" · 0.2s{RESET}")));
        assert!(!running.contains(&"x".repeat(30)));

        renderer.apply_outcome(
            &completed(1, "exited", Some(0), 1234),
            start + Duration::from_millis(300),
        );
        let settled = renderer.frame(start + Duration::from_millis(400), Some(40));
        assert!(settled.dynamic.len() > 3, "settled keeps the full reflow");
        assert!(settled
            .dynamic
            .iter()
            .all(|line| visible_width(line) <= 40));
        let last = settled.dynamic.last().unwrap();
        assert!(last.ends_with(&format!(" · 1.2s{RESET}")), "{last:?}");
        assert!(last.contains(&format!("{GREEN}✓{RESET}")), "{last:?}");
        assert!(settled.dynamic.iter().all(|line| !line.contains('…')));
    }

    #[test]
    fn live_renderer_reflows_heredoc_commands_as_real_lines() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        let command = "python - <<'PY'\nprint('hi')\nPY";
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, command), start);
        let running = renderer.frame(start + Duration::from_millis(200), Some(80));
        assert_eq!(
            running
                .dynamic
                .iter()
                .map(|line| strip_ansi(line))
                .collect::<Vec<_>>(),
            vec!["$ python - <<'PY'", "    print('hi')", "  PY · 0.2s"]
        );
        assert!(running.dynamic[1].starts_with(HEREDOC_GRAY_FOR_TEST));
        assert!(running.dynamic.iter().all(|line| !line.contains("\\u{a}")));

        renderer.apply_outcome(&completed(1, "exited", Some(0), 1200), start);
        let settled = renderer.frame(start + Duration::from_millis(300), Some(80));
        let stripped: Vec<String> = settled.dynamic.iter().map(|line| strip_ansi(line)).collect();
        assert_eq!(stripped[0], "$ python - <<'PY'");
        assert_eq!(stripped[1], "    print('hi')");
        assert_eq!(stripped[2], "  PY ✓ · 1.2s");
        assert!(settled.dynamic.iter().all(|line| line.ends_with(RESET)));
    }

    #[test]
    fn plain_display_renders_settled_commands_with_reflow_and_no_ansi() {
        let mut display = PlainDisplay::new("Provider", "model", None);
        let command = "python - <<'PY'\nprint('hi')\nPY";
        assert!(display.observe_outcome(&started(1, command)).is_empty());
        let lines = display.observe_outcome(&completed(1, "exited", Some(0), 1200));
        assert_eq!(
            lines,
            vec![
                "$ python - <<'PY'",
                "    print('hi')",
                "  PY ✓ · 1.2s",
            ]
        );
        assert!(lines.iter().all(|line| !line.contains('\x1b')));
        assert!(lines.iter().all(|line| !line.contains("\\u{a}")));
    }

    #[test]
    fn thinking_line_uses_dynamic_width_truncation() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        let frame = renderer.frame(start, Some(8));
        let line = &frame.dynamic[0];
        assert_eq!(visible_width(line), 8);
        assert!(line.starts_with(GRAY));
        assert!(line.ends_with(&format!("…{RESET}")));
    }

    #[test]
    fn dynamic_width_ignores_ansi_and_never_splits_multibyte_characters() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        let command = format!("{}{}", "é".repeat(50), "x".repeat(50));
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, &format!("{RED}ééé{RESET}{command}")), start);
        let frame = renderer.frame(start + Duration::from_millis(200), Some(32));
        let line = &frame.dynamic[0];
        assert_eq!(visible_width(line), 32);
        assert!(line.contains('…'));
        assert!(line.ends_with(&format!(" · 0.2s{RESET}")));
        // Raw escape bytes from the command are rendered as visible text,
        // never as live terminal control.
        assert!(!line.contains(RED));
        assert!(line.contains("\\u{1b}"));
        assert!(line.contains(RESET));

        let styled = format!("{GRAY}{BOLD}ab{RESET}");
        assert_eq!(visible_width(&styled), 2);
        assert_eq!(visible_width(&format!("{}{RESET}", "界".repeat(12))), 12);
    }

    #[test]
    fn dynamic_line_exactly_at_terminal_width_is_untouched() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        let width = 30;
        let command = "c".repeat(width - 9);
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, &command), start);
        let frame = renderer.frame(start + Duration::from_millis(200), Some(width));
        assert_eq!(strip_ansi(&frame.dynamic[0]), format!("$ {command} · 0.2s"));
        assert_eq!(visible_width(&frame.dynamic[0]), width);
        assert!(frame.dynamic[0].contains("\x1b[95m"));
        assert!(!frame.dynamic[0].contains('…'));
    }

    #[test]
    fn unknown_width_falls_back_to_80_columns() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, &"z".repeat(200)), start);
        let frame = renderer.frame(start + Duration::from_millis(200), None);
        assert_eq!(resolve_width(None), 80);
        assert_eq!(frame.dynamic.len(), 3, "three reflowed lines stay fully visible");
        assert!(frame
            .dynamic
            .iter()
            .all(|line| visible_width(line) <= 80));
        let last = frame.dynamic.last().unwrap();
        assert!(last.ends_with(&format!(" · 0.2s{RESET}")));
        assert!(frame.dynamic.iter().all(|line| !line.contains('…')));
    }

    #[test]
    fn no_usage_round_prints_no_stats_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(None), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start, None);
        assert!(frame.committed.iter().all(|line| !line.contains('↓')));
        assert!(frame.committed.iter().all(|line| !line.contains('↑')));
    }

    fn file(
        path: &str,
        classification: FileChangeClassification,
        added_lines: u64,
        removed_lines: u64,
        binary: bool,
    ) -> FileChange {
        FileChange {
            path: path.to_string(),
            classification,
            added_lines,
            removed_lines,
            binary,
        }
    }

    fn stats_summary() -> TurnSummary {
        TurnSummary {
            usage: UsageSums::from_value(&serde_json::json!({
                "prompt_tokens": 159_000,
                "completion_tokens": 2_900,
                "prompt_tokens_details": {"cached_tokens": 128_000},
                "completion_tokens_details": {"reasoning_tokens": 1_100},
                "cost": 0.0123
            })),
            requests: 4,
            tool_calls: 3,
            tool_failures: 0,
            peak_prompt_tokens: 96_000,
            trim_count: 0,
            trim_segments: 0,
            trim_bytes: 0,
            duration_ms: 52_300,
            session_active_ms: 91_400,
            context_note: None,
        }
    }

    #[test]
    fn compact_duration_reads_tenths_then_minutes_and_hours() {
        assert_eq!(compact_duration(0), "0.0s");
        assert_eq!(compact_duration(1_250), "1.2s");
        assert_eq!(compact_duration(59_940), "59.9s");
        assert_eq!(compact_duration(60_000), "1m 0s");
        assert_eq!(compact_duration(91_400), "1m 31s");
        assert_eq!(compact_duration(3_600_000), "1h 0m");
        assert_eq!(compact_duration(7_320_000), "2h 2m");
    }

    #[test]
    fn file_rows_format_each_classification_binary_and_the_ten_row_collapse() {
        let files = vec![
            file("src/new.rs", FileChangeClassification::Created, 12, 0, false),
            file("src/lib.rs", FileChangeClassification::Modified, 7, 3, false),
            file("old.txt", FileChangeClassification::Deleted, 0, 5, false),
            file("assets/logo.png", FileChangeClassification::Modified, 0, 0, true),
        ];
        assert_eq!(
            file_rows(&files, Style::Plain),
            vec![
                "  created src/new.rs · +12",
                "  modified src/lib.rs · +7 −3",
                "  deleted old.txt · −5",
                "  modified assets/logo.png · binary",
            ]
        );
        assert_eq!(
            file_rows(&files, Style::Ansi)[1],
            format!(
                "{GRAY}  {BOLD}{YELLOW}modified{RESET}{GRAY} {BOLD}{WHITE}src/lib.rs{RESET}{GRAY} · {BOLD}{GREEN}+7{RESET}{GRAY} {BOLD}{RED}−3{RESET}{GRAY}{RESET}"
            )
        );

        let many: Vec<FileChange> = (0..12)
            .map(|index| {
                file(
                    &format!("notes/{index}.txt"),
                    FileChangeClassification::Created,
                    1,
                    0,
                    false,
                )
            })
            .collect();
        let collapsed = file_rows(&many, Style::Plain);
        assert_eq!(collapsed.len(), 11);
        assert_eq!(collapsed[9], "  created notes/9.txt · +1");
        assert_eq!(collapsed[10], "  … and 2 more files");
        assert!(collapsed.iter().all(|line| !line.contains('\x1b')));
    }

    #[test]
    fn summary_composes_every_optional_segment_and_compacts_duration_tokens_cost_and_bytes() {
        let mut files = TurnFiles::default();
        files.accumulate(&[file(
            "src/lib.rs",
            FileChangeClassification::Modified,
            12,
            3,
            false,
        )]);
        let mut summary = stats_summary();
        summary.tool_failures = 1;
        summary.trim_count = 2;
        summary.trim_bytes = 412 * 1024;
        let display = TurnDisplay {
            provider: "DeepSeek".into(),
            model: "DeepSeek-V4.1-Flash-1214".into(),
            context_window: Some(1_000_000),
            context_management: true,
            collapse_trigger_percent: 50,
            turn_summary: true,
            edit_diff: EditDiff::default(),
            log_path: Some(PathBuf::from(
                r"C:\Users\ncode\.gev\sessions\2026-12-26_1531_gev-cli_a1b2c3\events.jsonl",
            )),
            files,
            direct_edits: TurnFiles::default(),
        };
        assert_eq!(
            display.summary_lines(&summary, Style::Plain),
            vec![
                "",
                "TURN SUMMARY",
                "DeepSeek | DeepSeek-V4.1-Flash-1214 · 52.3s · session 1m 31s · 4 rounds · 3 tool calls · 1 failed",
                "input 159k · fresh 31k · cache read 128k (81% hit) · output 2.9k (reasoning 1.1k) · $0.0123",
                "context peak 96k / 1.0M (9.6%) · trimmed 2 outputs · 412 KB dropped",
                "files 1 modified · +12 −3",
                "  modified src/lib.rs",
                r"log C:\Users\ncode\.gev\sessions\2026-12-26_1531_gev-cli_a1b2c3\events.jsonl",
            ]
        );
    }

    #[test]
    fn turn_summary_off_omits_the_block_but_keeps_the_log_line() {
        let mut display = PlainDisplay::new("Provider", "model", Some(128_000));
        display.display.set_log_path(Some(PathBuf::from("session/events.jsonl")));
        display.set_turn_summary(false);
        let lines = display.observe_outcome(&Outcome::TurnSummary(stats_summary()));
        assert_eq!(lines, vec!["log session/events.jsonl"]);
        assert!(lines.iter().all(|line| !line.contains("TURN SUMMARY")));
    }

    #[test]
    fn summary_omits_optional_segments_when_their_data_is_absent() {
        let summary = TurnSummary {
            usage: UsageSums::from_value(&serde_json::json!({
                "prompt_tokens": 8_000,
                "completion_tokens": 400
            })),
            requests: 1,
            tool_calls: 0,
            tool_failures: 0,
            peak_prompt_tokens: 8_000,
            trim_count: 0,
            trim_segments: 0,
            trim_bytes: 0,
            duration_ms: 1_250,
            session_active_ms: 0,
            context_note: None,
        };
        let display = TurnDisplay::new("Provider", "model", None);
        let lines = display.summary_lines(&summary, Style::Plain);
        assert_eq!(
            lines,
            vec![
                "",
                "TURN SUMMARY",
                "Provider | model · 1.2s · 1 round · 0 tool calls",
                "input 8k · output 400",
            ]
        );
        assert!(lines.iter().all(|line| !line.contains("fresh")));
        assert!(lines.iter().all(|line| !line.contains("cache")));
        assert!(lines.iter().all(|line| !line.contains("reasoning")));
        assert!(lines.iter().all(|line| !line.contains('$')));
        assert!(lines.iter().all(|line| !line.contains("context peak")));
        assert!(lines.iter().all(|line| !line.contains("trimmed")));
        assert!(lines.iter().all(|line| !line.contains("files ")));
        assert!(lines.iter().all(|line| !line.starts_with("log ")));

        // Context and trim are independent on the same metadata line.
        let mut context_only = display;
        context_only.context_window = Some(128_000);
        let with_peak = context_only.summary_lines(&summary, Style::Plain);
        assert!(with_peak.iter().any(|line| line == "context peak 8k / 128k (6.2%)"));
        assert!(with_peak.iter().all(|line| !line.contains("trimmed")));

        let mut trim_only = TurnDisplay::new("Provider", "model", None);
        trim_only.files.accumulate(&[file(
            "new.txt",
            FileChangeClassification::Created,
            4,
            0,
            false,
        )]);
        let mut trimmed = summary.clone();
        trimmed.trim_count = 1;
        trimmed.trim_bytes = 2048;
        let lines = trim_only.summary_lines(&trimmed, Style::Plain);
        assert!(lines
            .iter()
            .any(|line| line == "trimmed 1 output · 2 KB dropped"));
        assert!(lines.iter().all(|line| !line.contains("context peak")));
        assert!(lines.iter().any(|line| line == "files 1 created · +4 −0"));
        assert!(lines.iter().any(|line| line == "  created new.txt"));
    }

    #[test]
    fn fresh_input_and_hit_rate_arithmetic_subtract_cache_read_and_write() {
        assert_eq!(hit_percent(128_000, 159_000), 81);
        let summary = TurnSummary {
            usage: UsageSums::from_value(&serde_json::json!({
                "input_tokens": 100_000,
                "output_tokens": 2_000,
                "cache_read_input_tokens": 60_000,
                "cache_creation_input_tokens": 15_000,
                "cost": 2.5
            })),
            requests: 2,
            tool_calls: 1,
            tool_failures: 0,
            peak_prompt_tokens: 100_000,
            trim_count: 0,
            trim_segments: 0,
            trim_bytes: 0,
            duration_ms: 4_000,
            session_active_ms: 4_000,
            context_note: None,
        };
        let lines = TurnDisplay::new("Provider", "model", None)
            .summary_lines(&summary, Style::Plain);
        assert_eq!(
            lines[3],
            "input 100k · fresh 25k · cache read 60k (60% hit) · output 2k · $2.50"
        );
    }

    fn direct_edit_outcome(diff: DirectEditDiff) -> Outcome {
        Outcome::FileChanges {
            source: FileChangeSource::DirectEdit,
            shell_segment_ordinal: None,
            batch_id: 7,
            turn_id: 1,
            request_id: 2,
            files: vec![file(
                "src/lib.rs",
                FileChangeClassification::Modified,
                2,
                1,
                false,
            )],
            direct_diff: Some(diff),
        }
    }

    fn sample_diff() -> String {
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n+    more();\n }\n".to_string()
    }

    #[test]
    fn direct_edit_diff_full_renders_scrubbed_hunks_with_colour_and_plain_fallback() {
        let mut display = PlainDisplay::new("Provider", "model", None);
        display.set_edit_diff(EditDiff::Full);
        let compact = display.observe_outcome(&direct_edit_outcome(DirectEditDiff::Available(
            sample_diff(),
        )));
        assert_eq!(
            compact,
            vec![
                "Direct edit",
                "  modified src/lib.rs · +2 −1",
                "  @@ -1,3 +1,4 @@",
                "   fn main() {",
                "  -    old();",
                "  +    new();",
                "  +    more();",
                "   }",
            ]
        );
        assert!(compact.iter().all(|line| !line.contains('\x1b')));

        let mut renderer = LiveRenderer::new();
        renderer.set_edit_diff(EditDiff::Full);
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(
            &direct_edit_outcome(DirectEditDiff::Available(sample_diff())),
            start,
        );
        let rendered = renderer.frame(start, None).committed;
        let diff: Vec<String> = rendered
            .iter()
            .filter(|line| {
                line.contains("@@") || line.contains("old();") || line.contains("new();")
            })
            .cloned()
            .collect();
        assert!(diff[0].contains(&format!("{BOLD}{WHITE}@@ -1,3 +1,4 @@")));
        assert!(diff[1].contains(&format!("{BOLD}{RED}-    old();")));
        assert!(diff[2].contains(&format!("{BOLD}{GREEN}+    new();")));
        let start_index = rendered
            .iter()
            .position(|line| strip_ansi(line) == "Direct edit")
            .unwrap();
        let stripped: Vec<String> = rendered[start_index..]
            .iter()
            .map(|line| strip_ansi(line))
            .collect();
        assert_eq!(stripped, compact);
    }

    #[test]
    fn direct_edit_diff_off_renders_the_existing_row_only() {
        let mut display = PlainDisplay::new("Provider", "model", None);
        display.set_edit_diff(EditDiff::Off);
        let rows = display.observe_outcome(&direct_edit_outcome(DirectEditDiff::Available(
            sample_diff(),
        )));
        assert_eq!(
            rows,
            vec!["Direct edit", "  modified src/lib.rs · +2 −1"]
        );
    }

    #[test]
    fn direct_edit_diff_omitted_or_redacted_shows_reason_without_content() {
        for (diff, reason) in [
            (DirectEditDiff::OmittedSize, "diff omitted · exceeds 1 MiB cap"),
            (
                DirectEditDiff::Redacted,
                "diff omitted · secret content redacted",
            ),
            (
                DirectEditDiff::UnsafeToScrub,
                "diff omitted · cannot scrub secrets safely",
            ),
        ] {
            let mut display = PlainDisplay::new("Provider", "model", None);
            display.set_edit_diff(EditDiff::Full);
            let rows = display.observe_outcome(&direct_edit_outcome(diff));
            assert_eq!(
                rows,
                vec![
                    "Direct edit".to_string(),
                    "  modified src/lib.rs · +2 −1".to_string(),
                    format!("  {reason}"),
                ]
            );
            assert!(rows.iter().all(|line| !line.contains("old();")));
        }
    }

    #[test]
    fn plain_rendering_is_identical_text_without_escape_codes() {
        let mut display = PlainDisplay::new("Provider", "model", Some(128_000));
        display.display.set_log_path(Some(PathBuf::from("session/events.jsonl")));
        let rows = display.observe_outcome(&Outcome::FileChanges {
            source: FileChangeSource::ObservedWorktree,
            shell_segment_ordinal: Some(1),
            batch_id: 1,
            turn_id: 1,
            request_id: 1,
            files: vec![file(
                "src/new.rs",
                FileChangeClassification::Created,
                5,
                0,
                false,
            )],
            direct_diff: None,
        });
        let mut summary = stats_summary();
        summary.peak_prompt_tokens = 12_800;
        summary.trim_count = 1;
        summary.trim_bytes = 4096;
        let plain = display.observe_outcome(&Outcome::TurnSummary(summary.clone()));
        assert_eq!(rows, vec!["  created src/new.rs · +5"]);
        assert!(rows.iter().chain(&plain).all(|line| !line.contains('\x1b')));
        assert!(plain.iter().any(|line| line == "files 1 created · +5 −0"));
        assert!(plain.iter().any(|line| line == "log session/events.jsonl"));

        let styled = display.display.summary_lines(&summary, Style::Ansi);
        let stripped: Vec<String> = styled
            .iter()
            .map(|line| strip_ansi(line))
            .collect();
        assert_eq!(stripped, plain);
    }

    #[test]
    fn round_status_renders_under_the_round_header_in_the_same_block() {
        let status = RoundStatus {
            round: 90,
            active_ms: Some(1_296_000),
            timestamp: Some("2026-12-31 09:21:24 +08:00".to_string()),
        };
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "DeepSeek", "DeepSeek-V4.1-Flash-1214", None, start);
        // The turn's first round is already open: the status joins its header.
        renderer.apply_outcome(&Outcome::RoundStatus(status.clone()), start);
        renderer.flush_round_status();
        let frame = renderer.frame(start, None);
        let header = frame
            .committed
            .iter()
            .position(|line| strip_ansi(line) == "TURN 1 · ROUND 1")
            .expect("round header");
        assert_eq!(
            frame.committed[header],
            format!("{BOLD}TURN 1 · ROUND 1{RESET}")
        );
        // The status joins the same header block: the last committed line of
        // the opened round, right after its header and provider line.
        assert_eq!(
            frame.committed.last().unwrap(),
            &format!("{GRAY}Active: 21m 36s · 2026-12-31 09:21:24 +08:00{RESET}")
        );
        assert!(header < frame.committed.len() - 1);

        // A later round opens after the outcome is applied: the header and the
        // status line still print together, header first.
        renderer.apply_outcome(
            &Outcome::RoundStatus(RoundStatus {
                round: 91,
                active_ms: Some(1_296_000),
                timestamp: None,
            }),
            start,
        );
        renderer.begin_round(2, None, start);
        renderer.flush_round_status();
        let frame = renderer.frame(start, None);
        let header = frame
            .committed
            .iter()
            .position(|line| strip_ansi(line) == "TURN 1 · ROUND 2")
            .expect("round header");
        assert_eq!(
            frame.committed[header + 1],
            format!("{GRAY}Active: 21m 36s{RESET}")
        );
        // One update per due round: no second line, no empty block.
        assert_eq!(
            frame
                .committed
                .iter()
                .filter(|line| strip_ansi(line).starts_with("Active: "))
                .count(),
            2
        );
    }

    #[test]
    fn plain_display_prints_the_round_status_line() {
        let mut display = PlainDisplay::new("DeepSeek", "model", None);
        let status = RoundStatus {
            round: 90,
            active_ms: Some(1_296_000),
            timestamp: Some("2026-12-31 09:21:24 +08:00".to_string()),
        };
        assert_eq!(
            display.observe_outcome(&Outcome::RoundStatus(status)),
            vec!["Active: 21m 36s · 2026-12-31 09:21:24 +08:00"]
        );
        let clock_only = RoundStatus {
            round: 91,
            active_ms: None,
            timestamp: Some("2026-12-31 09:21:25 +08:00".to_string()),
        };
        assert_eq!(
            display.observe_outcome(&Outcome::RoundStatus(clock_only)),
            vec!["2026-12-31 09:21:25 +08:00"]
        );
    }

    #[test]
    fn live_renderer_places_file_rows_under_settled_commands_and_summary_after_answer() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "DeepSeek", "DeepSeek-V4.1-Flash-1214", Some(1_000_000), start);
        renderer.apply_outcome(&started(1, "cargo test --lib"), start);
        renderer.apply_outcome(&completed(1, "exited", Some(0), 1200), start);
        renderer.apply_outcome(
            &Outcome::FileChanges {
                source: FileChangeSource::ObservedWorktree,
                shell_segment_ordinal: Some(1),
                batch_id: 1,
                turn_id: 1,
                request_id: 1,
                files: vec![file(
                    "src/new.rs",
                    FileChangeClassification::Created,
                    5,
                    0,
                    false,
                )],
                direct_diff: None,
            },
            start,
        );
        renderer.display.set_log_path(Some(PathBuf::from("session/events.jsonl")));
        renderer.apply_outcome(
            &Outcome::AnswerCompleted {
                usage: None,
                disposition: AnswerDisposition::Final,
            },
            start,
        );
        renderer.apply_outcome(&Outcome::TurnSummary(stats_summary()), start);
        let frame = renderer.frame(start, None);
        let command = frame
            .committed
            .iter()
            .position(|line| strip_ansi(line).contains("$ cargo test --lib"))
            .expect("settled command line");
        assert_eq!(
            frame.committed[command + 1],
            format!(
                "{GRAY}  {BOLD}{GREEN}created{RESET}{GRAY} {BOLD}{WHITE}src/new.rs{RESET}{GRAY} · {BOLD}{GREEN}+5{RESET}{GRAY}{RESET}"
            )
        );
        let rule = frame
            .committed
            .iter()
            .position(|line| line.contains("TURN SUMMARY"))
            .expect("summary block");
        assert!(rule > command + 1);
        assert_eq!(frame.committed[rule - 1], "");
        assert!(frame.committed[rule + 2].contains("fresh") && frame.committed[rule + 2].contains("31k"));
        assert!(frame.committed[rule + 3].contains("context peak"));
        assert!(frame.committed[rule + 4].contains("files 1 created · +5 −0"));
        assert!(frame.committed[rule + 5].contains("  created src/new.rs"));
        assert!(frame.committed[rule + 6].contains("log session/events.jsonl"));
    }
    #[test]
    fn checkpoint_lines_render_gray_after_round_settled_lines_and_plain_identically() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(1, "cargo test"), start);
        renderer.apply_outcome(&completed(1, "exited", Some(0), 1200), start);
        renderer.apply_outcome(&answered(Some(usage(100, 20))), start);
        renderer.apply_outcome(
            &Outcome::Checkpoint {
                first_round: 5,
                last_round: 5,
                text: Some("Did work. Next step.".into()),
            },
            start,
        );
        renderer.apply_outcome(
            &Outcome::Checkpoint {
                first_round: 6,
                last_round: 10,
                text: None,
            },
            start,
        );
        let frame = renderer.frame(start, None);
        let command = frame
            .committed
            .iter()
            .position(|line| strip_ansi(line).contains("$ cargo test"))
            .expect("command line");
        let stats = frame
            .committed
            .iter()
            .position(|line| line.contains("100") && line.contains("[↑"))
            .expect("round stats");
        assert!(stats > command);
        assert_eq!(
            frame.committed[stats + 1],
            format!("{GRAY}checkpoint · Did work. Next step.{RESET}")
        );
        assert_eq!(
            frame.committed[stats + 2],
            format!("{GRAY}checkpoint · rounds 6–10 · no summary{RESET}")
        );

        let mut display = PlainDisplay::new("Provider", "model", None);
        assert_eq!(
            display.observe_outcome(&Outcome::Checkpoint {
                first_round: 5,
                last_round: 5,
                text: Some("Did work. Next step.".into()),
            }),
            vec!["checkpoint · Did work. Next step."]
        );
        assert_eq!(
            display.observe_outcome(&Outcome::Checkpoint {
                first_round: 6,
                last_round: 10,
                text: None,
            }),
            vec!["checkpoint · rounds 6–10 · no summary"]
        );
    }

    #[test]
    fn tool_result_trim_lines_render_gray_in_live_and_plain_identically() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(100, 20))), start);
        renderer.apply_outcome(
            &Outcome::ToolResultTrim {
                call_id: "call_3".into(),
                path: PathBuf::from("sessions/abc/trimmed-results/call_3.txt"),
                summary: "One parser test failed.\nMore detail.".into(),
            },
            start,
        );
        let frame = renderer.frame(start, None);
        assert_eq!(
            frame.committed.last().unwrap(),
            &format!("{GRAY}trimmed · call_3 · One parser test failed.{RESET}")
        );
        let mut display = PlainDisplay::new("Provider", "model", None);
        assert_eq!(
            display.observe_outcome(&Outcome::ToolResultTrim {
                call_id: "call_3".into(),
                path: PathBuf::from("sessions/abc/trimmed-results/call_3.txt"),
                summary: "One parser test failed.\nMore detail.".into(),
            }),
            vec!["trimmed · call_3 · One parser test failed."]
        );
    }

    #[test]
    fn collapse_lines_render_gray_in_live_and_plain_identically() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(100, 20))), start);
        let path = PathBuf::from("sessions/abc/segments/1234_First.md");
        renderer.apply_outcome(
            &Outcome::Collapse {
                first_round: 1,
                last_round: 5,
                path: path.clone(),
            },
            start,
        );
        let frame = renderer.frame(start, None);
        assert_eq!(
            frame.committed.last().unwrap(),
            &format!(
                "{GRAY}collapsed rounds 1–5 · saved at {}{RESET}",
                path.display()
            )
        );
        let stats = frame
            .committed
            .iter()
            .position(|line| line.contains("100") && line.contains("[↑"))
            .expect("round stats");
        assert!(frame.committed.len() > stats + 1);

        let mut display = PlainDisplay::new("Provider", "model", None);
        assert_eq!(
            display.observe_outcome(&Outcome::Collapse {
                first_round: 1,
                last_round: 5,
                path: path.clone(),
            }),
            vec![format!(
                "collapsed rounds 1–5 · saved at {}",
                path.display()
            )]
        );
    }

    #[test]
    fn summary_prints_collapsed_segment_counts_only_when_nonzero() {
        let mut display = TurnDisplay::new("Provider", "model", Some(128_000));
        let mut summary = stats_summary();
        summary.peak_prompt_tokens = 64_000;
        summary.trim_segments = 1;
        summary.trim_bytes = 2048;
        let lines = display.summary_lines(&summary, Style::Plain);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("trimmed 1 segment · 2 KB dropped")),
            "{lines:?}"
        );

        summary.trim_count = 2;
        summary.trim_bytes = 412 * 1024;
        let lines = display.summary_lines(&summary, Style::Plain);
        assert!(
            lines.iter().any(|line| line
                == "context peak 64k / 128k (50.0%) · trimmed 2 outputs · 1 segment · 412 KB dropped"),
            "{lines:?}"
        );

        summary.trim_segments = 0;
        let lines = display.summary_lines(&summary, Style::Plain);
        assert!(
            lines.iter().any(|line| line
                == "context peak 64k / 128k (50.0%) · trimmed 2 outputs · 412 KB dropped"),
            "{lines:?}"
        );
        assert!(lines.iter().all(|line| !line.contains("segment")));
    }

}
