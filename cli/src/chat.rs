//! Continuous-chat loop shared by `gev pro` and `gev session resume`.
//!
//! One Session, one logger and (when shell is enabled) one executor span
//! every turn. Answers stay on stdout, while prompts and renderers stay on
//! stderr, matching one-shot asks. EOF or Ctrl+C at the prompt ends cleanly;
//! Ctrl+C mid-turn cancels the active turn and returns to the prompt.
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use gev_ai::ailog::TargetInfo;
use gev_ai::client::AiConfig;
use gev_ai::context::HostPromptKind;
use gev_ai::session::Session;

use crate::ask::{Turn, CLI_SYSTEM_PROMPT};
use crate::prepare::PreparedAsk;
use crate::recording::Setting;
use crate::Store;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineRead {
    Line(String),
    Eof,
    Interrupt,
}

pub(crate) struct LoopInterrupt {
    guard: Option<crate::embedded::interrupt::Interrupt>,
}

impl LoopInterrupt {
    pub(crate) fn install() -> Self {
        Self {
            guard: crate::embedded::interrupt::Interrupt::install().ok(),
        }
    }

    pub(crate) fn latch(&self) -> &'static AtomicBool {
        match &self.guard {
            Some(guard) => guard.latch(),
            None => {
                // Only used when the platform interrupt guard could not be
                // installed; the loop then has no external cancellation.
                static NEVER: AtomicBool = AtomicBool::new(false);
                &NEVER
            }
        }
    }
}

pub(crate) fn read_terminal_line(prompt: &str, latch: &AtomicBool) -> LineRead {
    crate::embedded::interrupt::clear();
    // The inline editor owns the terminal only when both ends are a terminal;
    // anything else keeps the plain read_line path byte-identical to before.
    if std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stderr())
    {
        if let Some(read) = crate::line_editor::read_terminal_line(prompt, latch) {
            return read;
        }
    }
    read_plain_line(prompt, latch)
}

fn read_plain_line(prompt: &str, latch: &AtomicBool) -> LineRead {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut buf = String::new();
    match std::io::stdin().lock().read_line(&mut buf) {
        Ok(0) => LineRead::Eof,
        Ok(_) => {
            if latch.load(Ordering::SeqCst) {
                LineRead::Interrupt
            } else {
                LineRead::Line(buf.trim_end_matches(['\n', '\r']).to_string())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => LineRead::Interrupt,
        Err(_) => LineRead::Eof,
    }
}

pub(crate) fn write_answer(answer: &str, raw: bool) -> bool {
    let answer = crate::render::render_answer(
        answer,
        &crate::render::Gate::from_env(if raw {
            crate::render::RenderMode::Never
        } else {
            crate::render::RenderMode::Auto
        }),
    );
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    if lock.write_all(answer.as_bytes()).is_err() {
        return false;
    }
    if !answer.ends_with('\n') && lock.write_all(b"\n").is_err() {
        return false;
    }
    lock.flush().is_ok()
}

#[derive(Clone)]
pub(crate) struct ChatTurn {
    pub question: String,
    pub first_message: String,
    pub target: TargetInfo,
}

impl ChatTurn {
    pub(crate) fn bare(question: &str) -> Self {
        Self {
            question: question.to_string(),
            first_message: question.to_string(),
            target: TargetInfo {
                kind: "document",
                ranges: Vec::new(),
                breadcrumb: String::new(),
            },
        }
    }
}

pub(crate) fn run_shell_loop(
    session: Option<Session>,
    cfg: AiConfig,
    store: Option<Store>,
    system_prompt: &str,
    setting: Setting,
    shell: bool,
    scope: Option<gev_ai::exec::ExecScope>,
    schedule: Option<gev_ai::schedule::ScheduleSubmitter>,
    announce: Option<&str>,
    initial: Option<ChatTurn>,
    raw: bool,
    quiet: bool,
    recording_extra: Option<serde_json::Value>,
    latch: &AtomicBool,
    mut read: impl FnMut() -> LineRead,
) -> i32 {
    // On a terminal each turn's live display prints the provider/model
    // announce itself, as one-shot does; printing it here too would
    // duplicate it on the first turn. Off-terminal the plain fallback
    // keeps the one-time announce.
    if let Some(line) = announce_before_loop(
        if quiet { None } else { announce },
        std::io::IsTerminal::is_terminal(&std::io::stderr()),
    ) {
        eprintln!("{line}");
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    let mut chat = match crate::embedded::ShellChat::start(
        session,
        cfg,
        store,
        system_prompt,
        setting,
        shell,
        scope,
        schedule,
        quiet,
        recording_extra,
    ) {
        Ok(chat) => chat,
        Err(error) => {
            eprintln!("gev: {error}");
            return 1;
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (
            session,
            cfg,
            store,
            system_prompt,
            setting,
            shell,
            scope,
            schedule,
            announce,
            initial,
            quiet,
            recording_extra,
            latch,
            read,
        );
        eprintln!("gev: shell execution is unavailable on this platform");
        return 1;
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let mut pending = initial;
        loop {
            if let Some(turn) = pending.take() {
                match chat.run_turn(&turn.question, turn.first_message, &turn.target, latch) {
                    Ok(Some(answer)) => {
                        let _ = write_answer(&answer, raw);
                    }
                    Ok(None) => {}
                    Err(reason) => {
                        eprintln!("gev: {reason}");
                        break;
                    }
                }
            }
            match read() {
                LineRead::Line(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    pending = Some(ChatTurn::bare(trimmed));
                }
                LineRead::Eof | LineRead::Interrupt => break,
            }
        }
        chat.finish(latch)
    }
}

pub(crate) fn run_pro(
    initial: Option<&Turn>,
    prepared: PreparedAsk,
    ai_path: &Path,
    state_path: Option<&Path>,
    raw: bool,
    quiet: bool,
    log: bool,
    no_log: bool,
    allow_schedule: bool,
) -> i32 {
    let interrupt = LoopInterrupt::install();
    let latch = interrupt.latch();
    run_pro_with_reader(
        initial, prepared, ai_path, state_path, raw, quiet, log, no_log, allow_schedule, latch,
        || read_terminal_line("> ", latch),
    )
}

pub(crate) fn run_pro_with_reader(
    initial: Option<&Turn>,
    prepared: PreparedAsk,
    ai_path: &Path,
    state_path: Option<&Path>,
    raw: bool,
    quiet: bool,
    log: bool,
    no_log: bool,
    allow_schedule: bool,
    latch: &AtomicBool,
    mut read: impl FnMut() -> LineRead,
) -> i32 {
    use crate::prepare::shell_scope::{self, ShellPreparation};
    let cfg = prepared.config.clone();
    let agents = crate::agents_md::load(cfg.agents_md);
    let system_prompt = crate::agents_md::system_prompt(CLI_SYSTEM_PROMPT, &agents);
    if !quiet {
        if let Some(line) = agents.announce_line() {
            eprintln!("{line}");
        }
    }
    let recording_extra = (!agents.files.is_empty())
        .then(|| serde_json::json!({ "agents_md": agents.recording_json() }));
    let setting = Setting::resolve(
        &cfg,
        HostPromptKind::Cli,
        log,
        no_log,
        prepared.log_dir.as_deref(),
        &crate::prepare::env_get,
    );
    let (shell, scope) = match shell_scope::prepare(&prepared, ai_path, state_path) {
        Ok(ShellPreparation::Disabled) => (false, None),
        Ok(ShellPreparation::Enabled(scope)) => (true, scope),
        Err(error) => {
            eprintln!("gev: {error}");
            return 1;
        }
    };
    let schedule = (allow_schedule && cfg.schedule_tool)
        .then(|| crate::daemon::schedule_submitter(ai_path, &cfg, scope.as_ref()));
    let initial = initial.map(|turn| ChatTurn {
        question: turn.question.clone(),
        first_message: turn.first_message(cfg.context_policy),
        target: turn.target.clone(),
    });
    let announce = format!("{} | {}", cfg.provider_name, cfg.model);
    run_shell_loop(
        None,
        cfg,
        prepared.store,
        &system_prompt,
        setting,
        shell,
        scope,
        schedule,
        Some(&announce),
        initial,
        raw,
        quiet,
        recording_extra,
        latch,
        &mut read,
    )
}

fn announce_before_loop<'a>(announce: Option<&'a str>, stderr_is_terminal: bool) -> Option<&'a str> {
    if stderr_is_terminal {
        None
    } else {
        announce
    }
}

#[cfg(test)]
mod tests {
    use super::announce_before_loop;

    #[test]
    fn shell_loop_announce_only_off_terminal() {
        assert_eq!(announce_before_loop(Some("P | m"), true), None);
        assert_eq!(announce_before_loop(Some("P | m"), false), Some("P | m"));
        assert_eq!(announce_before_loop(None, false), None);
    }
}
