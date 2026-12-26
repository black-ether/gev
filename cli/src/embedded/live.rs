//! Live terminal presentation for embedded shell asks.
//!
//! The renderer state and frame computation are pure, testable functions;
//! this module's terminal wrapper only adds the TTY/VT checks, the 100 ms
//! ticker and the cursor-up redraw.

use std::fs::File;
use std::io::Write;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gev_ai::client::Usage;
use gev_ai::exec::ExecutionId;
use gev_ai::session::{Outcome, Session};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GRAY: &str = "\x1b[90m";
const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const THINKING_WORDS: [&str; 3] = ["thinking", "cooking", "let me cook"];
const TICK: Duration = Duration::from_millis(100);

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
    context_window: Option<u64>,
    pending_stats: Option<String>,
    finished: bool,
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
            context_window: None,
            pending_stats: None,
            finished: false,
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
        self.begin_round(1, context_window, now);
        self.committed
            .push(format!("{GRAY}gev: asking {provider} ({model})…{RESET}"));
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
        self.committed.push(format!(
            "{BOLD}TURN {} · ROUND {}{RESET}",
            self.turn, self.round
        ));
        let word = THINKING_WORDS[((round.saturating_sub(1)) as usize) % THINKING_WORDS.len()];
        self.thinking = Some(Thinking { word, started: now });
    }

    pub(crate) fn push_note(&mut self, line: String) {
        self.committed.push(line);
    }

    pub(crate) fn apply_outcome(&mut self, outcome: &Outcome, now: Instant) {
        match outcome {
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

    pub(crate) fn frame(&self, now: Instant) -> Frame {
        let mut dynamic = Vec::new();
        if let Some(thinking) = &self.thinking {
            let ticks = now
                .saturating_duration_since(thinking.started)
                .as_millis()
                / TICK.as_millis();
            let dots = 1 + (ticks % 3) as usize;
            dynamic.push(format!(
                "{GRAY}{}{}{RESET}",
                thinking.word,
                ".".repeat(dots)
            ));
        } else {
            for execution in &self.executions {
                dynamic.push(execution_line(execution, now));
            }
        }
        Frame {
            committed: self.committed.clone(),
            dynamic,
        }
    }

    fn finish_thinking(&mut self) {
        if let Some(thinking) = self.thinking.take() {
            self.committed
                .push(format!("{GRAY}{}...{RESET}", thinking.word));
        }
    }

    fn record_usage(&mut self, usage: Option<&Usage>) {
        let current = usage.and_then(TokenCounts::from_usage);
        self.pending_stats = current.and_then(|current| {
            let line = stats_line(
                self.round,
                self.previous_usage,
                current,
                self.context_window,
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
        if !self.executions.is_empty() {
            let lines: Vec<String> = self
                .executions
                .iter()
                .map(|execution| execution_line(execution, now))
                .collect();
            self.committed.extend(lines);
            self.executions.clear();
        }
        if let Some(stats) = self.pending_stats.take() {
            self.committed.push(stats);
        }
    }
}

fn execution_line(execution: &Execution, now: Instant) -> String {
    match execution.state {
        ExecutionState::Running { started } => {
            let seconds = now.saturating_duration_since(started).as_secs_f64();
            format!(
                "{GRAY}$ {} · {:.1}s{RESET}",
                execution.command, seconds
            )
        }
        ExecutionState::Settled { ok, duration_ms } => {
            let (color, mark) = if ok { (GREEN, "✓") } else { (RED, "✗") };
            let seconds = duration_ms as f64 / 1000.0;
            format!(
                "{color}$ {} {mark}{RESET} · {:.1}s",
                execution.command, seconds
            )
        }
    }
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

fn percent_change(round: u64, previous: Option<u64>, current: Option<u64>) -> Option<i64> {
    if round <= 1 {
        return None;
    }
    let (current, previous) = (current?, previous?);
    if previous == 0 {
        return (current == 0).then_some(0);
    }
    Some(
        (((current as f64 - previous as f64) / previous as f64) * 100.0).round() as i64,
    )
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

fn percentage_color(percentage: f64) -> &'static str {
    if percentage >= 10.0 { YELLOW } else { GREEN }
}

fn stats_part(
    arrow: &str,
    current: Option<u64>,
    previous: Option<u64>,
    round: u64,
) -> String {
    let tokens = current.map(compact_tokens).unwrap_or_else(|| "?".to_string());
    let bump = percent_change(round, previous, current);
    match bump {
        Some(value) => {
            let color = percentage_color(value as f64);
            format!("[{arrow}{tokens}|{color}{value}%{GRAY}]")
        }
        None => format!("[{arrow}{tokens}]"),
    }
}

fn context_part(prompt: u64, window: u64) -> Option<String> {
    if window == 0 {
        return None;
    }
    let percentage = (prompt as f64 / window as f64) * 100.0;
    let shown = (percentage * 10.0).round() / 10.0;
    let color = percentage_color(shown);
    Some(format!(
        " · [{color}{shown:.1}%{GRAY}/{}]",
        compact_window(window)
    ))
}

fn stats_line(
    round: u64,
    previous: Option<TokenCounts>,
    current: TokenCounts,
    context_window: Option<u64>,
) -> Option<String> {
    if !current.present() {
        return None;
    }
    let (previous_prompt, previous_completion) = previous
        .map(|counts| (counts.prompt, counts.completion))
        .unwrap_or((None, None));
    let mut line = if round <= 1 {
        format!(
            "{GRAY}[↓{}]·[↑{}]",
            current.prompt.map(compact_tokens).unwrap_or_else(|| "?".to_string()),
            current
                .completion
                .map(compact_tokens)
                .unwrap_or_else(|| "?".to_string())
        )
    } else {
        format!(
            "{GRAY}{}·{}",
            stats_part("↓", current.prompt, previous_prompt, round),
            stats_part("↑", current.completion, previous_completion, round)
        )
    };
    if let (Some(prompt), Some(window)) = (current.prompt, context_window) {
        if let Some(part) = context_part(prompt, window) {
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
        let frame = self.renderer.frame(now);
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
        if !std::io::stderr().is_terminal() {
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
    ) {
        let now = Instant::now();
        let mut shared = self.lock();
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
        for outcome in batch {
            shared.renderer.apply_outcome(outcome, now);
        }
        let ordinal = session.request_ordinal();
        while shared.renderer.turn() > 0 && ordinal > shared.renderer.round() {
            let next = shared.renderer.round() + 1;
            let context_window = session.config().and_then(|cfg| cfg.context_window);
            shared.renderer.begin_round(next, context_window, now);
        }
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
    use gev_ai::session::{AnswerDisposition, ExecResultSummary};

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

    #[test]
    fn started_execution_produces_a_ticking_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&started(7, "cargo test --lib"), start);
        let early = renderer.frame(start + Duration::from_millis(200));
        assert_eq!(
            early.dynamic[0],
            format!("{GRAY}$ cargo test --lib · 0.2s{RESET}")
        );
        let later = renderer.frame(start + Duration::from_millis(1700));
        assert_eq!(
            later.dynamic[0],
            format!("{GRAY}$ cargo test --lib · 1.7s{RESET}")
        );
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
        let partial = renderer.frame(start + Duration::from_millis(2000));
        assert_eq!(
            partial.dynamic[0],
            format!("{GRAY}$ first command · 2.0s{RESET}")
        );
        assert_eq!(
            partial.dynamic[1],
            format!("{GREEN}$ second command ✓{RESET} · 1.2s")
        );

        renderer.apply_outcome(
            &completed(1, "exited", Some(9), 500),
            start + Duration::from_millis(2100),
        );
        let done = renderer.frame(start + Duration::from_millis(5000));
        assert_eq!(
            done.dynamic[0],
            format!("{RED}$ first command ✗{RESET} · 0.5s")
        );
        assert_eq!(
            done.dynamic[1],
            format!("{GREEN}$ second command ✓{RESET} · 1.2s")
        );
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
        let frame = renderer.frame(start + Duration::from_millis(9000));
        assert_eq!(
            frame.dynamic[0],
            format!("{GREEN}$ slow measured ✓{RESET} · 4.2s")
        );
    }

    #[test]
    fn stats_line_compacts_tokens_and_round_one_has_no_percentage() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(17_000, 6_200))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("round-one stats line");
        assert_eq!(stats, &format!("{GRAY}[↓17k]·[↑6.2k]{RESET}"));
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
        let line = stats_line(2, Some(previous), current, None).expect("stats");
        assert_eq!(
            line,
            format!(
                "{GRAY}[↓11k|{YELLOW}10%{GRAY}]·[↑5.5k|{GREEN}9%{GRAY}]{RESET}"
            )
        );

        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(Some(usage(10_000, 5_000))), start);
        renderer.begin_round(2, None, start);
        renderer.apply_outcome(&answered(Some(usage(11_000, 5_450))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains("[↓11k|"))
            .expect("round-two stats line");
        assert!(stats.contains("10%"));
        assert!(stats.contains("9%"));
        assert!(stats.contains(YELLOW));
        assert!(stats.contains(GREEN));
    }

    #[test]
    fn stats_line_shows_context_usage_when_window_is_known() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", Some(1_000_000), start);
        renderer.apply_outcome(&answered(Some(usage(72_000, 6_200))), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("stats line");
        assert_eq!(
            stats,
            &format!(
                "{GRAY}[↓72k]·[↑6.2k] · [{GREEN}7.2%{GRAY}/1.0M]{RESET}"
            )
        );
        assert_eq!(compact_window(1_000_000), "1.0M");
        assert_eq!(compact_window(128_000), "128k");

        let at_threshold = stats_line(
            1,
            None,
            TokenCounts {
                prompt: Some(12_800),
                completion: Some(1),
            },
            Some(128_000),
        )
        .expect("threshold stats");
        assert_eq!(
            at_threshold,
            format!(
                "{GRAY}[↓12.8k]·[↑1] · [{YELLOW}10.0%{GRAY}/128k]{RESET}"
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
        let frame = renderer.frame(start);
        let stats = frame
            .committed
            .iter()
            .find(|line| line.contains('↓'))
            .expect("stats line");
        assert_eq!(stats, &format!("{GRAY}[↓17k]·[↑6.2k]{RESET}"));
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
        let frame = renderer.frame(start);
        let round_one = frame
            .committed
            .iter()
            .find(|line| line.contains("[↓9.2k]"))
            .expect("round-one stats");
        assert_eq!(
            round_one,
            &format!(
                "{GRAY}[↓9.2k]·[↑1k] · [{GREEN}7.2%{GRAY}/128k]{RESET}"
            )
        );
        let round_two = frame
            .committed
            .iter()
            .find(|line| line.contains("[↓9.2k|"))
            .expect("round-two stats");
        assert_eq!(
            round_two,
            &format!(
                "{GRAY}[↓9.2k|{GREEN}0%{GRAY}]·[↑1k|{GREEN}0%{GRAY}] · [{YELLOW}14.4%{GRAY}/64k]{RESET}"
            )
        );
    }

    #[test]
    fn no_usage_round_prints_no_stats_line() {
        let mut renderer = LiveRenderer::new();
        let start = Instant::now();
        renderer.start_ask(1, "Provider", "model", None, start);
        renderer.apply_outcome(&answered(None), start);
        renderer.apply_outcome(&Outcome::TurnEnded, start);
        let frame = renderer.frame(start);
        assert!(frame.committed.iter().all(|line| !line.contains('↓')));
        assert!(frame.committed.iter().all(|line| !line.contains('↑')));
    }
}
