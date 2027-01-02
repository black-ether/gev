//! `gev` — the lightweight AI executable (A8a.1).
//!
//! The primary user-facing command: ask a question
//! from the shell, answered by the shared gev-ai
//! engine over the same provider configuration,
//! state and credential store the editor
//! (gev-editor) uses. This binary links gev-ai and
//! nothing else — no editor, no rrg library, no
//! tree-sitter, no ratatui/crossterm/syntect — so
//! there is no editor machinery here to initialise;
//! the boundary is the manifest, not discipline.
//!
//! A8a.1 scope (A8 plan R4, as corrected by Jojo
//! during this checkpoint — the `ask` verb is
//! REMOVED from the design): the one direct AI
//! invocation form, `gev "question"` (shape-checked
//! per R3.2 — the path-like guard has no override;
//! `--` exists solely as the near-miss subcommand
//! guard's override), plus `--help`, `--version`.
//! Document-free questions only.
//!
//! A leading `--log` requests research recording. An embedded ask
//! defaults to recording with effective SHELL. The CLI speaks with its OWN
//! empty host prompt — never the editor's document-protocol core: the
//! session is handed the CLI's prompt through gev-ai's host-prompt
//! substitution, the configured `system_prompt_extra` composes before it,
//! and the editor's `system_content` is neither used nor changed.
//!
//! A8b adds first-run authentication and setup:
//! from a clean configuration home (or a configured
//! provider whose credential is missing), the ask
//! runs the provider-driven setup dialogue FIRST —
//! the editor's A6g semantics in terminal form, over
//! the same gev-ai management and gevcard surfaces,
//! with no duplicated logic — and then answers the
//! original question in the same invocation. Setup
//! needs a terminal: with stdin/stderr not a TTY it
//! refuses by name and sends nothing.
//!
//! A8j binds `gev open` and `gev new` to the registered editor.
//! They share the native argv launcher used by `gev ext run`. The editor
//! manifest supplies each argv prefix and the child owns the terminal.
//!
//! A8e adds the configuration surface as
//! `gev model` — Jojo's simplification of the
//! plan's full `gev config` design: everything
//! under it is provider/model configuration, so
//! one word names it. Five forms (status, list,
//! use, add, rm, key — see the model section
//! below), all presentation over the same gev-ai
//! management operations the editor drives.
//! `gev config` returns as the settings surface
//! (`list` / `set` / `unset`) over the shared
//! `gev_ai::settings` core; bare config on a terminal
//! opens the interactive settings page, and on a
//! non-TTY prints usage.
//! Pipes and `--file` are A8f — those routes are
//! usage errors here that name their checkpoint,
//! never silent stubs.
//!
//! A8e follow-up (Jojo's hands-on corrections):
//! bare `gev model` on a real terminal opens an
//! interactive provider picker (the verbs stay
//! as the scriptable forms); the add flow asks
//! name → endpoint → key → model and NEVER asks
//! an auth type — a CLI-added provider is Stored
//! auth, the A6g ordinary default; and the
//! masked key entry renders one mask glyph per
//! character with a live cursor, bracketed paste
//! handled, so typed and pasted keys are visible
//! as they land (the value itself never is).
//!
//! A8f adds pipes and document context: piped
//! stdin is the question when no question
//! argument is given, and the document beside an
//! argument question; `--file <path>` makes a
//! file the document; `--provider`/`--model`
//! select for one invocation only (no state
//! writes). A document turn rides the shared
//! Session machinery over a SNAPSHOT of the
//! document — the bytes gev read at invocation
//! start, identified by their content hash —
//! and context products are built from that snapshot,
//! never from a re-read. Structure for a source
//! file comes from the `rrg` companion
//! SUBPROCESS (sibling-first discovery, one
//! `--json` invocation, hash-verified against
//! the snapshot — the contract is written down
//! in docs/archive/checkpoints/A8F-RECOVERY.md before the code); gev
//! never links rrg. Without rrg the turn degrades
//! to the plain document, announced on stderr.
//!
//! A8h adds command generation: `gev -c
//! "instruction"` prints ONE shell command for
//! the instruction and never executes it — there
//! is no code path from the generated text to a
//! shell; the text is printed, full stop. It has
//! its own CLI-owned system prompt (the command
//! prompt, naming the target shell dialect) and
//! rides the ask path wholesale — resolution, the
//! A8d freshness gate, invocation-local
//! overrides, the `--log` opt-in. The shell is
//! chosen by `--shell <name>` when given, else
//! detected from environment evidence (never
//! from the OS alone): on Windows the
//! `PSModulePath` footprints distinguish
//! PowerShell 7 from Windows PowerShell 5.1, with
//! `COMSPEC` → cmd behind them; on Unix the
//! `$SHELL` basename. No document context and no
//! pipes for `-c` in v1 — a content-bearing pipe
//! beside `-c` is a usage error. On a real
//! terminal the cleaned command is also copied
//! to the clipboard — on Windows through the
//! Win32 clipboard API, which reports real
//! success or failure; elsewhere through an
//! OSC 52 sequence on stderr, so stdout stays
//! the bare command even then. Off a terminal
//! (a pipe, a redirect, captured output) no
//! copy is attempted at all.
//!
//! Output contract: stdout carries ONLY the
//! committed Final answer (buffered — no streamed
//! deltas), rendered as markdown on a terminal
//! unless `--raw`; piped or redirected it is the
//! raw markdown byte-for-byte. Progress,
//! notices and errors go to stderr. Exit codes:
//! 0 success, 1 runtime failure (refusals, network),
//! 2 usage error, 3 unconfirmed shell shutdown, 130 interrupted.

mod agents_md;
mod ask;
mod chat;
mod clipboard;
mod command;
mod daemon;
#[path = "embedded/diagnostics.rs"]
mod diagnostics;
mod document;
mod embedded;
mod extensions;
mod help;
mod line_editor;
mod sfx;
mod notify;
mod model_cmd;
mod model_picker;
mod prepare;
mod profile_cmd;
mod config_cmd;
mod config_ui;
mod prompt;
mod recording;
mod render;
mod session_cmd;
mod session_driver;
mod setup;
mod shell;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod update;
#[cfg(test)]
mod tests;

pub(crate) use ask::Turn;
pub(crate) use recording::attach_cli_logger;
#[cfg(test)]
pub(crate) use document::SnapshotDoc;
pub(crate) use model_cmd::checked_slice;
pub(crate) use prepare::{env_get, refusal_text, resolve_selection, Selection};
pub(crate) use prompt::{Prompt, TerminalPrompt};
pub(crate) use setup::Store;

use std::ffi::OsString;

use ask::{ask, AskSpec};
use command::{command_route, parse_command_args};
use document::{near_miss_subcommand, path_like_input};
use model_cmd::model;
use shell::SUPPORTED_SHELLS;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    if args.first().is_none_or(|arg| arg != "--recover") {
        if let Err(error) = update::transaction::startup() {
            eprintln!("gev: {error}");
            std::process::exit(1);
        }
    }
    std::process::exit(run_invocation(&args, collect_piped_stdin));
}

// Called only after the AI route and its arguments have been validated.
fn collect_piped_stdin() -> Result<Option<String>, i32> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return Ok(None);
    }
    let mut buf = String::new();
    match std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut buf) {
        Ok(_) => Ok(Some(buf)),
        Err(e) => {
            eprintln!("gev: stdin could not be read: {e}");
            Err(1)
        }
    }
}

#[cfg(test)]
fn run(args: &[String]) -> i32 {
    run_with_stdin(args, None)
}

#[cfg(test)]
fn run_with_stdin(args: &[String], piped: Option<&str>) -> i32 {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    run_invocation(&args, || Ok(piped.map(str::to_owned)))
}

fn parse_help_invocation(args: &[OsString]) -> Option<(help::Page, bool)> {
    let mut page = None;
    let mut no_color = false;
    for arg in args {
        match arg.to_str()? {
            "--help" | "-h" => {
                if page.is_some() {
                    return None;
                }
                page = Some(help::Page::Main);
            }
            "--help-all" => {
                if page.is_some() {
                    return None;
                }
                page = Some(help::Page::All);
            }
            "--no-color" => no_color = true,
            _ => return None,
        }
    }
    page.map(|page| (page, no_color))
}

fn run_invocation(
    args: &[OsString],
    read_stdin: impl FnOnce() -> Result<Option<String>, i32>,
) -> i32 {
    if let Some((page, no_color)) = parse_help_invocation(args) {
        use std::io::IsTerminal as _;
        let color = help::color_enabled(
            no_color,
            std::io::stdout().is_terminal(),
            std::env::var_os("NO_COLOR").as_deref(),
        );
        print!("{}", help::render(page, color));
        return 0;
    }
    let first = args.first().and_then(|arg| arg.to_str());
    match first {
        Some("--version") if args.len() == 1 => {
            println!("gev {VERSION}");
            return 0;
        }
        Some("--serve-ai") => {
            if args.len() != 1 {
                eprintln!("Usage: gev --serve-ai");
                return 2;
            }
            return daemon::serve().map_or_else(daemon::report_error, |()| 0);
        }
        Some("--close-session") => {
            if args.len() != 2 {
                eprintln!("Usage: gev --close-session <session-id>");
                return 2;
            }
            return daemon::close_session(&args[1].to_string_lossy());
        }
        Some("--attach") => {
            if args.len() != 2 {
                eprintln!("Usage: gev --attach <turn-id>");
                return 2;
            }
            return match daemon::attach(&args[1].to_string_lossy()) {
                Ok(answer) => {
                    use std::io::Write as _;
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
            };
        }
        Some("--cancel-turn") => {
            if args.len() != 2 {
                eprintln!("Usage: gev --cancel-turn <turn-id>");
                return 2;
            }
            return daemon::cancel_turn(&args[1].to_string_lossy());
        }
        Some(action @ ("--update" | "--rollback")) => {
            if args.len() != 1 {
                eprintln!("Usage: gev {action}");
                return 2;
            }
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            return update::run(action == "--rollback");
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            {
                eprintln!("gev: no update packages for this platform");
                return 1;
            }
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        Some("--recover") => {
            if args.len() != 1 {
                eprintln!("Usage: gev --recover");
                return 2;
            }
            return update::transaction::recover();
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        Some("--managed-install") => return update::transaction::install_command(&args[1..]),
        Some(command @ ("open" | "new")) => {
            return extensions::run_registered("gev-editor", command, &args[1..]);
        }
        Some("daemon") => return daemon::daemon_command(&args[1..]),
        Some("jobs") => return daemon::jobs_command(&args[1..]),
        Some("notify") => return notify::run(&args[1..]),
        Some("session") => return session_cmd::session_command(&text_args(&args[1..])),
        Some("model") => return model(&text_args(&args[1..])),
        Some("profile") => return profile_cmd::profile_command_route(&text_args(&args[1..])),
        Some("config") => return config_cmd::config_command_route(&text_args(&args[1..])),
        Some("pro") => return pro_route(&text_args(&args[1..])),
        Some("ext") => return extensions::run(&args[1..]),
        _ => {}
    }
    if let Some(alias) = first {
        if let Some(code) = extensions::run_alias(alias, &args[1..]) {
            return code;
        }
    }
    ai_route(&text_args(args), read_stdin)
}

fn text_args(args: &[OsString]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
}

// ---- The ask route's grammar (A8f) ---------------
//
// The ask flags lead the question: `--log` (no
// value), `--file <path>`, `--provider <name>`,
// `--model <id>`, `--session <id|new>`, in any
// order, each at most meaningful once (a repeat's
// last value wins).
// The first non-flag token starts the question;
// every remaining token joins it, and a `--` token
// among them is a usage error — flags never appear
// inside a question. A leading `--` before the
// question only sets the near-miss guard override.
// Parsing is pure (no I/O), so
// the whole grammar is unit-pinnable; the route
// then applies the path-like guard to the question
// tokens exactly as the pre-A8f grammar did, and
// resolves piped stdin.

struct AskArgs {
    log: bool,
    no_log: bool,
    raw: bool,
    markdown: bool,
    quiet: bool,
    no_quiet: bool,
    sfx: Option<bool>,
    shell: Option<bool>,
    backend: Option<daemon::Backend>,
    file: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    /// The C1 per-invocation profile selection
    /// (`--profile <name>`), a name only.
    profile: Option<String>,
    /// The PG4 session selection as given: `new`
    /// (create a daemon-retained session) or a retained
    /// session's id (resume it). `None` is the stateless
    /// default.
    session: Option<String>,
    /// The PG5 detachment flag: dispatch the turn as a
    /// daemon-owned execution.
    detach: bool,
    /// The question tokens, when any were given.
    /// `None` — flags only, or no arguments at
    /// all — leaves the question to piped stdin.
    question_tokens: Option<Vec<String>>,
    /// A leading `--` bypasses only the near-miss subcommand guard.
    near_miss_bypass: bool,
}

/// `gev pro` arguments: the continuous agent session over the ordinary
/// selection, recording, output and shell flags. The optional first prompt
/// runs as turn 1 before the loop drops to the `> ` prompt.
struct ProArgs {
    selection: Selection,
    log: bool,
    no_log: bool,
    raw: bool,
    markdown: bool,
    quiet: bool,
    no_quiet: bool,
    sfx: Option<bool>,
    question: Option<String>,
}

#[derive(Debug)]
enum AskParseError {
    /// A leading `--` token that is not an ask flag
    /// and not the bare `--` near-miss guard override.
    UnknownFlag(String),
    /// A value flag with no value after it (or
    /// another flag where its value belongs).
    MissingValue(&'static str),
    /// A `--` token after the question started.
    FlagInQuestion(String),
    /// A `--shell` value that is not a supported
    /// shell name (A8h).
    UnknownShell(String),
    /// A token in the `-c` form that is neither
    /// the instruction nor a flag (A8h).
    ExtraArgument(String),
    /// A flag that belongs to the ask form used
    /// with `-c` (A8h): `--file`.
    NotWithCommand(&'static str),
    /// A leading `--backend` value that is not
    /// `embedded` or `daemon`.
    InvalidBackend,
    /// The removed `--longer` flag: the error points at `gev pro`.
    LongerRemoved,
    /// A flag that belongs to another route and not `gev pro`.
    NotWithPro(&'static str),
}

impl AskParseError {
    fn render(&self) -> String {
        match self {
            AskParseError::UnknownFlag(flag) => {
                format!("gev: unknown flag {flag} (see `gev --help`)\n")
            }
            AskParseError::MissingValue(flag) => {
                format!("gev: {flag} needs a value (see `gev --help`)\n")
            }
            AskParseError::FlagInQuestion(flag) => format!(
                "gev: flags must lead the question — {flag} comes after \
                 it started (see `gev --help`)\n"
            ),
            AskParseError::UnknownShell(name) => format!(
                "gev: unknown shell '{name}' — supported shells: \
                 {SUPPORTED_SHELLS} (see `gev --help`)\n"
            ),
            AskParseError::ExtraArgument(token) => format!(
                "gev: unexpected argument {token} — `gev -c` takes \
                 exactly one instruction (see `gev --help`)\n"
            ),
            AskParseError::NotWithCommand(flag) => format!(
                "gev: {flag} does not apply to `gev -c` (see `gev --help`)\n"
            ),
            AskParseError::InvalidBackend => {
                "gev: --backend expects embedded or daemon\n".to_string()
            }
            AskParseError::LongerRemoved => {
                "gev: --longer was removed — use `gev pro` for the continuous agent \
                 session (see `gev --help`)\n"
                    .to_string()
            }
            AskParseError::NotWithPro(flag) => format!(
                "gev: {flag} does not apply to `gev pro` (see `gev --help`)\n"
            ),
        }
    }
}

fn parse_ask_args(args: &[String]) -> Result<AskArgs, AskParseError> {
    let mut parsed = AskArgs {
        log: false,
        no_log: false,
        raw: false,
        markdown: false,
        quiet: false,
        no_quiet: false,
        sfx: None,
        shell: None,
        backend: None,
        file: None,
        provider: None,
        model: None,
        profile: None,
        session: None,
        detach: false,
        question_tokens: None,
        near_miss_bypass: false,
    };
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-a" | "--agent" => {
                // No-op alias: shell execution is on by default.
                parsed.shell = Some(true);
                i += 1;
            }
            "--no-shell" => {
                parsed.shell = Some(false);
                i += 1;
            }
            "--backend" => {
                let backend = match args.get(i + 1).map(String::as_str) {
                    Some("embedded") => daemon::Backend::Embedded,
                    Some("daemon") => daemon::Backend::Daemon,
                    _ => return Err(AskParseError::InvalidBackend),
                };
                parsed.backend = Some(backend);
                i += 2;
            }
            "--log" => {
                parsed.log = true;
                parsed.no_log = false;
                i += 1;
            }
            "--no-log" => {
                parsed.no_log = true;
                parsed.log = false;
                i += 1;
            }
            "--longer" => return Err(AskParseError::LongerRemoved),
            "--raw" => {
                parsed.raw = true;
                parsed.markdown = false;
                i += 1;
            }
            "--markdown" => {
                parsed.markdown = true;
                parsed.raw = false;
                i += 1;
            }
            "--quiet" => {
                parsed.quiet = true;
                parsed.no_quiet = false;
                i += 1;
            }
            "--no-quiet" => {
                parsed.no_quiet = true;
                parsed.quiet = false;
                i += 1;
            }
            "--sfx" => {
                parsed.sfx = Some(true);
                i += 1;
            }
            "--no-sfx" => {
                parsed.sfx = Some(false);
                i += 1;
            }
            "--detach" => {
                parsed.detach = true;
                i += 1;
            }
            "--file" | "--provider" | "--model" | "--session" | "--profile" => {
                // The error names the flag as a
                // literal, not the borrowed token.
                let flag: &'static str = match arg {
                    "--file" => "--file",
                    "--provider" => "--provider",
                    "--session" => "--session",
                    "--profile" => "--profile",
                    _ => "--model",
                };
                let value = match args.get(i + 1) {
                    Some(value) if !value.starts_with("--") => value.clone(),
                    _ => return Err(AskParseError::MissingValue(flag)),
                };
                match arg {
                    "--file" => parsed.file = Some(value),
                    "--provider" => parsed.provider = Some(value),
                    "--session" => parsed.session = Some(value),
                    "--profile" => parsed.profile = Some(value),
                    _ => parsed.model = Some(value),
                }
                i += 2;
            }
            "--" => {
                parsed.near_miss_bypass = true;
                i += 1;
                break;
            }
            _ if arg.starts_with("--") => {
                return Err(AskParseError::UnknownFlag(arg.to_string()));
            }
            _ => break,
        }
    }
    let rest = &args[i..];
    if !rest.is_empty() {
        if let Some(flag) = rest
            .iter()
            .find(|a| a.starts_with("--") || a.as_str() == "-a")
        {
            if flag == "--longer" {
                return Err(AskParseError::LongerRemoved);
            }
            return Err(AskParseError::FlagInQuestion(flag.clone()));
        }
        parsed.question_tokens = Some(rest.to_vec());
    }
    Ok(parsed)
}

fn parse_pro_args(args: &[String]) -> Result<ProArgs, AskParseError> {
    let parsed = parse_ask_args(args)?;
    if parsed.backend == Some(daemon::Backend::Daemon) {
        return Err(AskParseError::NotWithPro("--backend daemon"));
    }
    if parsed.session.is_some() {
        return Err(AskParseError::NotWithPro("--session"));
    }
    if parsed.detach {
        return Err(AskParseError::NotWithPro("--detach"));
    }
    if parsed.file.is_some() {
        return Err(AskParseError::NotWithPro("--file"));
    }
    if !parsed.near_miss_bypass {
        if let Some(first) = parsed
            .question_tokens
            .as_ref()
            .and_then(|tokens| tokens.first())
        {
            if first.starts_with('-') {
                return Err(AskParseError::UnknownFlag(first.clone()));
            }
        }
    }
    Ok(ProArgs {
        selection: Selection {
            provider: parsed.provider,
            model: parsed.model,
            profile: parsed.profile,
            shell: parsed.shell,
        },
        log: parsed.log,
        no_log: parsed.no_log,
        raw: parsed.raw,
        markdown: parsed.markdown,
        quiet: parsed.quiet,
        no_quiet: parsed.no_quiet,
        sfx: parsed.sfx,
        question: parsed.question_tokens.map(|tokens| tokens.join(" ")),
    })
}

fn pro_route(args: &[String]) -> i32 {
    let parsed = match parse_pro_args(args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprint!("{}", err.render());
            return 2;
        }
    };
    crate::ask::pro(&crate::ask::ProSpec {
        question: parsed.question,
        selection: parsed.selection,
        log: parsed.log,
        no_log: parsed.no_log,
        raw: parsed.raw,
        markdown: parsed.markdown,
        quiet: parsed.quiet,
        no_quiet: parsed.no_quiet,
        sfx: parsed.sfx,
    })
}

/// The ask route: parse, guard, resolve stdin,
/// and run the ask. Stdin's two roles (A8f,
/// plan §3): with no question argument, piped
/// text IS the question; beside an argument
/// question, piped text is the turn's document.
/// Whitespace-only piped text is no input at all.
/// `--file` and a content-bearing pipe are two
/// document sources for one turn — refused as
/// ambiguous, a usage error, before anything is
/// read or sent. Read piped text only after validating the argv grammar.
fn ai_route(
    args: &[String],
    read_stdin: impl FnOnce() -> Result<Option<String>, i32>,
) -> i32 {
    let (mut backend, mut backend_explicit, args) = match args {
        [flag, value, rest @ ..] if flag == "--backend" => match value.as_str() {
            "embedded" => (daemon::Backend::Embedded, true, rest),
            "daemon" => (daemon::Backend::Daemon, true, rest),
            _ => {
                eprintln!("gev: --backend expects embedded or daemon");
                return 2;
            }
        },
        [flag] if flag == "--backend" => {
            eprintln!("gev: --backend expects embedded or daemon");
            return 2;
        }
        _ => (daemon::Backend::Embedded, false, args),
    };
    if let Some(command) = parse_command_args(args) {
        if backend == daemon::Backend::Daemon {
            eprintln!("gev: --backend daemon does not apply to `gev -c`");
            return 2;
        }
        return match command {
            Ok(parsed) => match read_stdin() {
                Ok(piped) => command_route(parsed, piped.as_deref()),
                Err(code) => code,
            },
            Err(err) => {
                eprint!("{}", err.render());
                2
            }
        };
    }
    let parsed = match parse_ask_args(args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprint!("{}", err.render());
            return 2;
        }
    };
    if let Some(parsed_backend) = parsed.backend {
        backend = parsed_backend;
        backend_explicit = true;
    }
    if parsed.shell == Some(false)
        && (backend == daemon::Backend::Daemon || parsed.session.is_some() || parsed.detach)
    {
        let conflict = if parsed.session.is_some() {
            "--session"
        } else if parsed.detach {
            "--detach"
        } else {
            "--backend daemon"
        };
        eprintln!(
            "gev: --no-shell cannot be combined with {conflict} — the daemon \
             resolves shell capability from the profile"
        );
        return 2;
    }
    // PG4: retained sessions are a daemon feature, so
    // `--session` selects the daemon backend — except
    // against an explicit `--backend embedded`, which
    // it contradicts (a usage error, never a silent
    // choice between the two). PG5: `--detach` is a
    // daemon feature the same way, with the same rule.
    if parsed.quiet
        && (backend == daemon::Backend::Daemon || parsed.session.is_some() || parsed.detach)
    {
        eprintln!(
            "gev: --quiet cannot be combined with the daemon backend, --session or --detach \
             — quiet output is available for ordinary embedded asks only"
        );
        return 2;
    }
    let needs_daemon = parsed.session.is_some() || parsed.detach;
    let backend = match (needs_daemon, backend, backend_explicit) {
        (true, daemon::Backend::Embedded, true) => {
            if parsed.session.is_some() {
                eprintln!(
                    "gev: --session needs the AI daemon backend, not --backend embedded"
                );
            } else {
                eprintln!(
                    "gev: --detach needs the AI daemon backend, not --backend embedded"
                );
            }
            return 2;
        }
        (true, _, _) => daemon::Backend::Daemon,
        (false, backend, _) => backend,
    };
    if let Some(tokens) = &parsed.question_tokens {
        if tokens.len() == 1 && !parsed.near_miss_bypass {
            if let Some(intended) = near_miss_subcommand(&tokens[0]) {
                eprintln!(
                    "gev: unknown subcommand '{}' — did you mean gev {intended}?",
                    tokens[0]
                );
                return 2;
            }
        }
        if let Some(input) = path_like_input(tokens) {
            eprintln!(
                "gev: {input} looks like a file path — open it with \
                 `gev open <path>`"
            );
            return 2;
        }
    }
    let piped = match read_stdin() {
        Ok(piped) => piped,
        Err(code) => return code,
    };
    let piped = piped.as_deref();
    let piped_text = piped.filter(|text| !text.trim().is_empty());
    if parsed.file.is_some() && piped_text.is_some() {
        eprintln!(
            "gev: --file and piped stdin cannot both supply the document \
             — use one or the other (see `gev --help`)"
        );
        return 2;
    }
    let (question, stdin_context) = match (&parsed.question_tokens, &piped_text) {
        (Some(tokens), _) => (tokens.join(" "), piped_text.map(|t| t.to_string())),
        (None, Some(text)) => (text.trim().to_string(), None),
        (None, None) => {
            use std::io::IsTerminal as _;
            let color = help::color_enabled(
                false,
                std::io::stderr().is_terminal(),
                std::env::var_os("NO_COLOR").as_deref(),
            );
            eprint!("{}", help::render(help::Page::Main, color));
            return 2;
        }
    };
    ask(&AskSpec {
        question,
        stdin_context,
        file: parsed.file,
        selection: Selection {
            provider: parsed.provider,
            model: parsed.model,
            profile: parsed.profile,
            shell: parsed.shell,
        },
        log: parsed.log,
        no_log: parsed.no_log,
        raw: parsed.raw,
        markdown: parsed.markdown,
        quiet: parsed.quiet,
        no_quiet: parsed.no_quiet,
        sfx: parsed.sfx,
        backend,
        session: parsed.session,
        detach: parsed.detach,
    })
}
