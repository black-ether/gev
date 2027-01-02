use std::io::Write;
use std::path::PathBuf;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::time::Instant;

use gev_ai::client::{AiConfig, AiProviders};

use crate::daemon;
use crate::document::{build_file_document, SnapshotDoc};
use crate::prepare::{dispatch_after_prepare, env_get, prepare_for_backend, Selection};
use crate::prompt::{Prompt, TerminalPrompt};
use crate::diagnostics::{Diagnostics, FlushWindow};
use crate::recording::Setting;
use crate::session_driver;
use crate::setup::Store;

/// One ask, fully specified (A8f): the question,
/// its optional document sources (a `--file`
/// path, or piped stdin as context — the route
/// has already refused the two together), the
/// invocation-local selection, and the log flag.
pub(super) struct AskSpec {
    pub(super) question: String,
    pub(super) stdin_context: Option<String>,
    pub(super) file: Option<String>,
    pub(super) selection: Selection,
    pub(super) log: bool,
    pub(super) no_log: bool,
    /// `--raw`: print committed answers unrendered.
    pub(super) raw: bool,
    /// `--markdown`: force markdown rendering over a profile's off default.
    pub(super) markdown: bool,
    /// `--quiet`: answer on stdout, one receipt line on stderr.
    pub(super) quiet: bool,
    /// `--no-quiet`: force ordinary output over a profile's quiet default.
    pub(super) no_quiet: bool,
    /// `--sfx` / `--no-sfx`: applies this run and persists to
    /// ai.toml. `None` leaves the configured setting alone.
    pub(super) sfx: Option<bool>,
    pub(super) backend: daemon::Backend,
    /// The PG4 session selection as given on the
    /// command line (`new` or a session id); `None`
    /// is the stateless default.
    pub(super) session: Option<String>,
    /// The PG5 detachment selection: the turn runs as
    /// a daemon-owned execution that survives this
    /// client disconnecting.
    pub(super) detach: bool,
}

/// `gev pro`: one continuous agent session over the ordinary embedded
/// preparation, optionally started with a first prompt (turn 1).
pub(super) struct ProSpec {
    pub(super) question: Option<String>,
    pub(super) selection: Selection,
    pub(super) log: bool,
    pub(super) no_log: bool,
    pub(super) raw: bool,
    pub(super) markdown: bool,
    pub(super) quiet: bool,
    pub(super) no_quiet: bool,
    pub(super) sfx: Option<bool>,
}

pub(super) fn pro(spec: &ProSpec) -> i32 {
    let Some(ai_path) = gev_ai::paths::config_file_path_with(&env_get, "ai.toml") else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home \
             directory), so no provider configuration can be loaded"
        );
        return 1;
    };
    let state_path: Option<PathBuf> =
        gev_ai::paths::config_file_path_with(&env_get, "state.toml");
    let mut prompt = TerminalPrompt::new();
    let mut prepared = match prepare_for_backend(
        &mut prompt,
        &ai_path,
        state_path.as_deref(),
        &spec.selection,
    ) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    crate::prepare::apply_sfx(&mut prepared, spec.sfx, &ai_path);
    let raw = !effective_markdown(spec.markdown, spec.raw, prepared.config.markdown);
    let quiet = effective_quiet(spec.quiet, spec.no_quiet, prepared.config.quiet);
    let allow_schedule = spec.selection.shell != Some(false);
    let initial = spec.question.as_deref().map(Turn::bare);
    crate::chat::run_pro(
        initial.as_ref(),
        prepared,
        &ai_path,
        state_path.as_deref(),
        raw,
        quiet,
        spec.log,
        spec.no_log,
        allow_schedule,
    )
}

pub(super) fn ask(spec: &AskSpec) -> i32 {
    let mut prompt = TerminalPrompt::new();
    ask_with_prompt(spec, &mut prompt)
}

fn ask_with_prompt(spec: &AskSpec, prompt: &mut dyn Prompt) -> i32 {
    let Some(ai_path) = gev_ai::paths::config_file_path_with(&env_get, "ai.toml") else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home \
             directory), so no provider configuration can be loaded"
        );
        return 1;
    };
    let state_path: Option<PathBuf> =
        gev_ai::paths::config_file_path_with(&env_get, "state.toml");
    // The document is built before any provider
    // work: a file that cannot be read refuses
    // the invocation before resolution, setup or
    // network use.
    let turn = match build_turn(spec) {
        Ok(turn) => turn,
        Err(code) => return code,
    };
    if spec.backend == daemon::Backend::Daemon {
        // Daemon mode: the client resolves nothing. The daemon is
        // the executing runtime and the sole configuration
        // authority — it resolves at dispatch under the selection
        // names alone (PG2). The client contributes the document,
        // the question, and the log setting; the configured log
        // directory is read from the providers file for that alone,
        // without resolving a provider.
        if !ai_path.exists() {
            eprintln!("gev: the daemon needs an existing keyless provider configuration");
            return 1;
        }
        let log_dir_cfg = AiProviders::load_from(&ai_path).log_dir;
        let (profile_recording, profile_markdown, profile_quiet) =
            profile_presentation(&ai_path, state_path.as_deref(), spec.selection.profile.as_deref());
        let recording = if spec.log {
            true
        } else if spec.no_log {
            false
        } else {
            profile_recording
        };
        let markdown = effective_markdown(spec.markdown, spec.raw, profile_markdown);
        let _quiet = effective_quiet(spec.quiet, spec.no_quiet, profile_quiet);
        let session = spec.session.as_ref().map(|value| {
            if value == "new" {
                daemon::SessionSel::create()
            } else {
                daemon::SessionSel::resume(value.clone())
            }
        });
        deliver_plain(!markdown, daemon::ask(
            &turn,
            &spec.selection,
            CLI_SYSTEM_PROMPT,
            &ai_path,
            recording,
            log_dir_cfg.as_deref(),
            session,
            spec.detach,
        ))
    } else {
        let prepared = match prepare_for_backend(
            prompt,
            &ai_path,
            state_path.as_deref(),
            &spec.selection,
        ) {
            Ok(prepared) => prepared,
            Err(code) => return code,
        };
        let raw = !effective_markdown(spec.markdown, spec.raw, prepared.config.markdown);
        let quiet = effective_quiet(spec.quiet, spec.no_quiet, prepared.config.quiet);
        dispatch_after_prepare(
            &turn,
            prepared,
            spec.log,
            spec.no_log,
            raw,
            quiet,
            spec.sfx,
            spec.selection.shell != Some(false),
            &ai_path,
            state_path.as_deref(),
        )
    }
}

pub(crate) fn effective_markdown(
    flag_markdown: bool,
    flag_raw: bool,
    profile_markdown: bool,
) -> bool {
    if flag_markdown {
        true
    } else if flag_raw {
        false
    } else {
        profile_markdown
    }
}

pub(crate) fn effective_quiet(flag_quiet: bool, flag_no_quiet: bool, profile_quiet: bool) -> bool {
    if flag_quiet {
        true
    } else if flag_no_quiet {
        false
    } else {
        profile_quiet
    }
}

fn profile_presentation(
    ai_path: &std::path::Path,
    state_path: Option<&std::path::Path>,
    profile_arg: Option<&str>,
) -> (bool, bool, bool) {
    let defaults = (
        gev_ai::client::DEFAULT_RECORDING,
        gev_ai::client::DEFAULT_MARKDOWN,
        gev_ai::client::DEFAULT_QUIET,
    );
    let slice = match state_path {
        Some(path) => gev_ai::aistate::load_from_path_checked(path).unwrap_or_default(),
        None => gev_ai::aistate::AiSlice::default(),
    };
    let name = match gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        profile_arg,
    ) {
        Ok(name) => name,
        Err(_) => return defaults,
    };
    let profiles_dir = ai_path
        .parent()
        .map(|dir| dir.join("profiles"))
        .unwrap_or_default();
    match gev_ai::profile::load_profile_effective(&profiles_dir, &name) {
        Ok(profile) => (
            profile.recording.unwrap_or(defaults.0),
            profile.markdown.unwrap_or(defaults.1),
            profile.quiet.unwrap_or(defaults.2),
        ),
        Err(_) => defaults,
    }
}

pub(super) fn deliver_plain(raw: bool, result: Result<String, i32>) -> i32 {
    match result {
        Ok(answer) => {
            let answer = crate::render::render_answer(
                &answer,
                &crate::render::Gate::from_env(if raw {
                    crate::render::RenderMode::Never
                } else {
                    crate::render::RenderMode::Auto
                }),
            );
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            let _ = lock.write_all(answer.as_bytes());
            if !answer.ends_with('\n') {
                let _ = lock.write_all(b"\n");
            }
            let _ = lock.flush();
            0
        }
        Err(code) => code,
    }
}

/// Assemble the turn from the ask's document
/// source: `--file` builds the file's snapshot
/// document; piped stdin becomes the piped-input
/// document; neither is a bare question over the
/// empty document.
fn build_turn(spec: &AskSpec) -> Result<Turn, i32> {
    if let Some(file) = &spec.file {
        let doc = build_file_document(file)?;
        return Ok(Turn::with_doc(&spec.question, doc));
    }
    if let Some(text) = &spec.stdin_context {
        let doc = SnapshotDoc::from_piped(text);
        return Ok(Turn::with_doc(&spec.question, doc));
    }
    Ok(Turn::bare(&spec.question))
}

/// One turn's payload: the question (the log's
/// and the send's own record), the target
/// descriptor the logger records, and the optional
/// document snapshot the initial context is built
/// from (`None` for a document-free ask). The
/// first user message is computed at send time
/// from the resolved configuration's context policy
/// (contract C9): the bare question, or the
/// document's policy assembly.
pub(super) struct Turn {
    pub(super) question: String,
    pub(super) target: gev_ai::ailog::TargetInfo,
    pub(super) doc: Option<SnapshotDoc>,
}

impl Turn {
pub(super)     fn bare(question: &str) -> Turn {
        Turn {
            question: question.to_string(),
            target: gev_ai::ailog::TargetInfo {
                kind: "document",
                ranges: Vec::new(),
                breadcrumb: String::new(),
            },
            doc: None,
        }
    }

pub(super)     fn with_doc(question: &str, doc: SnapshotDoc) -> Turn {
        let target = gev_ai::ailog::TargetInfo {
            kind: "document",
            ranges: if doc.lines.is_empty() {
                Vec::new()
            } else {
                vec![(1, doc.lines.len())]
            },
            breadcrumb: doc.name.clone(),
        };
        Turn {
            question: question.to_string(),
            target,
            doc: Some(doc),
        }
    }

    /// The first user message under the resolved
    /// context policy.
pub(super)     fn first_message(&self, policy: gev_ai::client::ContextPolicy) -> String {
        match &self.doc {
            Some(doc) => doc.context_message(policy, &self.question),
            None => self.question.clone(),
        }
    }
}

/// The CLI's own host system prompt: its content,
/// owned here, never the editor's document-protocol
/// core (`gev_ai::context::system_content` — neither
/// called nor changed by this package). Empty by
/// design: a document-free question needs no host
/// instructions. The session is handed it through
/// gev-ai's host-prompt substitution
/// (`Session::set_system_prompt`), which composes the
/// configured layer 1 (`system_prompt_extra`) before
/// this host layer on the wire.
pub(super) const CLI_SYSTEM_PROMPT: &str = "";

pub(super) fn run_turn(
    turn: &Turn,
    cfg: &AiConfig,
    store: Option<Store>,
    log_dir_cfg: Option<&str>,
    log: bool,
    no_log: bool,
    announce: &str,
    system_prompt: &str,
    kind: gev_ai::context::HostPromptKind,
    allow_edit: bool,
    quiet: bool,
    schedule: Option<gev_ai::schedule::ScheduleSubmitter>,
) -> Result<String, i32> {
    if !quiet {
        eprintln!("{announce}");
    }
    let setting = Setting::resolve(cfg, kind, log, no_log, log_dir_cfg, &env_get);
    let sink = (setting != Setting::Off).then(Diagnostics::stderr).flatten();
    let mut driver = session_driver::Driver::new_embedded(cfg.clone(), store, system_prompt, kind, setting);
    if allow_edit {
        driver.enable_embedded_cli_edits();
    }
    let interrupt = (schedule.is_some() || (allow_edit && cfg.edit_tool))
        .then(|| crate::embedded::interrupt::Interrupt::install().ok())
        .flatten();
    let interrupted = || interrupt.as_ref().is_some_and(|interrupt| interrupt.latch().load(std::sync::atomic::Ordering::Acquire));
    if let Some(submit) = schedule {
        driver
            .attach_schedule_submitter(submit)
            .expect("new one-shot session");
    }
    let mut output = session_driver::Output::default();
    let mut plain_display = crate::embedded::live::PlainDisplay::new(
        &cfg.provider_name,
        &cfg.model,
        cfg.context_window,
    );
    plain_display.set_turn_summary(cfg.turn_summary);
    plain_display.set_edit_diff(cfg.edit_diff);
    let display = std::rc::Rc::new(std::cell::RefCell::new(plain_display));
    let emit_display = display.clone();
    let capture_display = display;
    let quiet_display = std::rc::Rc::new(std::cell::RefCell::new(
        crate::embedded::live::QuietDisplay::default(),
    ));
    let emit_quiet = quiet_display.clone();
    let capture_quiet = quiet_display.clone();
    let sfx = std::rc::Rc::new(std::cell::RefCell::new(crate::sfx::Sfx::new(cfg.sfx)));
    let emit_sfx = sfx.clone();
    let driven = catch_unwind(AssertUnwindSafe(|| {
        driver.drive_embedded(
            &turn.question,
            turn.first_message(cfg.context_policy),
            &turn.target,
            sink.as_ref(),
            interrupted,
            |event| {
                if let session_driver::Event::Engine(outcome) = &event {
                    emit_sfx.borrow_mut().observe(outcome);
                    if quiet {
                        emit_quiet.borrow_mut().observe_outcome(outcome);
                    } else {
                        let lines = emit_display.borrow_mut().observe_outcome(outcome);
                        for line in lines {
                            eprintln!("{line}");
                        }
                    }
                }
                output.apply(event);
                true
            },
            |_| {},
            |batch, session| {
                if !quiet {
                    for outcome in batch {
                        if let gev_ai::session::Outcome::ScheduleAccepted(receipt) = outcome {
                            eprintln!("gev: {receipt}");
                        }
                    }
                }
                capture_display.borrow_mut().set_log_path_from_session(session);
                capture_quiet
                    .borrow_mut()
                    .set_log_path_from_session(session);
            },
        );
    }));
    let retired = catch_unwind(AssertUnwindSafe(|| driver.cancel()));
    let window = FlushWindow(Instant::now());
    driver.finish_recording(sink, None, window);
    let recorded_session = driver.recorded_session_id();
    if let Err(panic) = driven.and(retired) {
        resume_unwind(panic);
    }
    let result = if kind == gev_ai::context::HostPromptKind::CliCommand {
        output.finish_command()
    } else {
        output.finish()
    };
    if quiet {
        eprintln!(
            "{}",
            quiet_display
                .borrow()
                .receipt_line(result.is_ok(), std::time::SystemTime::now())
        );
    }
    if kind != gev_ai::context::HostPromptKind::CliCommand {
        sfx.borrow_mut().finish(result.is_ok(), interrupted(), true);
        crate::recording::print_resume_hint(recorded_session.as_deref());
    }
    if result.is_err() && interrupted() {
        Err(130)
    } else {
        result
    }
}
