use std::io::Write;
use std::path::PathBuf;

use gev_ai::client::AiConfig;

use crate::ask::{run_turn, Turn};
use crate::clipboard::copy_command_to_clipboard;
use crate::prepare::{env_get, prepare, Selection};
use crate::prompt::{Prompt, TerminalPrompt};
use crate::setup::Store;
use crate::shell::{
    command_system_prompt, env_string, parent_shell, parse_shell_dialect, resolve_command_shell,
    ShellBasis, ShellDialect,
};
use crate::AskParseError;

// ---- Command generation (A8h) -------------------
//
// `gev -c "instruction"` prints ONE shell command
// for the instruction. Generation only: the text
// is printed, never executed — this module has no
// path from a model's reply to a shell. The form
// rides the ask path (resolution, the A8d
// freshness gate, invocation-local overrides,
// credential rules, the `--log` opt-in) with its
// own CLI-owned system prompt naming the target
// shell dialect.
//
// Grammar: `-c` is found while the leading ask
// flags are still being scanned (`--log`,
// `--provider`, `--model`, `--shell` may precede
// it); `-c` takes exactly one instruction token;
// after it, only flags may follow (`--shell`
// commonly rides there: `gev -c "…" --shell
// pwsh`). A `-c` appearing after a question token
// is just question text — the ask route owns it.

/// The tag names whose blocks count as the
/// model's reasoning, not its command (follow-up
/// 4, adopted from aichat's cleaner via Hana's
/// A8h reference): the two spellings reasoning
/// models emit inline, matched case-insensitively.
const THINK_TAG_NAMES: [&str; 2] = ["think", "thinking"];

/// If a think opening tag starts at byte `i` of
/// `bytes` — `<name`, a name from
/// THINK_TAG_NAMES (ASCII case-insensitive),
/// followed by `>`, whitespace, `/` or the end of
/// the input — return the tag name's length.
/// Byte scanning is safe here: the tag syntax is
/// pure ASCII, and no byte of a multi-byte UTF-8
/// character can equal one of those ASCII bytes.
fn think_open_tag_at(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'<') || bytes.get(i + 1) == Some(&b'/') {
        return None;
    }
    let rest = &bytes[i + 1..];
    for name in THINK_TAG_NAMES {
        let name = name.as_bytes();
        if rest.len() >= name.len() && rest[..name.len()].eq_ignore_ascii_case(name) {
            match rest.get(name.len()) {
                None => return Some(name.len()),
                Some(&b) if b == b'>' || b == b'/' || b.is_ascii_whitespace() => {
                    return Some(name.len());
                }
                _ => {}
            }
        }
    }
    None
}

/// Find the end of the first think closing tag at
/// or after byte `from` — `</name`, optional
/// whitespace, then `>` — returning the index
/// just past that `>`. Either recognised name
/// closes a block: reasoning ends at the first
/// close tag, whatever spelling opened it.
fn think_close_tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let rest = &bytes[i + 2..];
            for name in THINK_TAG_NAMES {
                let name = name.as_bytes();
                if rest.len() >= name.len() && rest[..name.len()].eq_ignore_ascii_case(name) {
                    let mut j = i + 2 + name.len();
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b'>') {
                        return Some(j + 1);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Remove every think block from the reply
/// (follow-up 4): a paired block goes whole,
/// fences and all; a tag that never closes takes
/// the rest of the reply with it — a reply that
/// opens a think block and never leaves it is all
/// reasoning and no command. A self-closing tag
/// (`<think/>`) has no block and only the tag
/// goes. Hand-rolled scanning, no regex: the rule
/// stays small, deterministic and auditable, in
/// the codebase's style. Deliberately naive in
/// one recorded way (the A8h cleaner is defensive,
/// not a parser): a command whose literal text
/// contains a think tag loses everything from
/// that tag on, exactly as a fenced command block
/// inside reasoning is lost with the block.
fn strip_think_blocks(answer: &str) -> String {
    let bytes = answer.as_bytes();
    let mut out = String::with_capacity(answer.len());
    let mut segment = 0;
    let mut i = 0;
    while i < bytes.len() {
        if think_open_tag_at(bytes, i).is_some() {
            // The opening tag runs to its `>`; no
            // `>` at all means the tag itself is
            // the tail of the reply.
            let Some(gt) = bytes[i..].iter().position(|&b| b == b'>') else {
                out.push_str(&answer[segment..i]);
                return out;
            };
            let tag_end = i + gt + 1;
            out.push_str(&answer[segment..i]);
            if bytes[tag_end - 2] == b'/' {
                // Self-closing: nothing follows it
                // that belongs to a block.
                segment = tag_end;
                i = tag_end;
                continue;
            }
            match think_close_tag_end(bytes, tag_end) {
                Some(end) => {
                    segment = end;
                    i = end;
                }
                None => return out,
            }
        } else {
            i += 1;
        }
    }
    out.push_str(&answer[segment..]);
    out
}

/// The model's reply, made printable as the
/// command, in the pinned order (follow-up 4):
/// think blocks stripped first (see
/// `strip_think_blocks`), the result trimmed,
/// ONE surrounding Markdown fence stripped when
/// the model disobeyed the prompt and wrapped
/// its answer anyway (defensive; the fence's
/// language-tag line goes with it), and a final
/// trim. Anything else is verbatim. The result
/// may be EMPTY — an empty reply, or one that
/// was only reasoning, only whitespace or only a
/// fence — and the caller treats that as a
/// generation failure, never as a command.
pub(super) fn clean_command_output(answer: &str) -> String {
    let stripped = strip_think_blocks(answer);
    let text = stripped.trim();
    if text.len() >= 6 && text.starts_with("```") && text.ends_with("```") {
        let inner = &text[3..text.len() - 3];
        let inner = match inner.find('\n') {
            Some(idx) => &inner[idx + 1..],
            None => inner,
        };
        return inner.trim().to_string();
    }
    text.to_string()
}

/// The `-c` form, fully parsed: the instruction,
/// the shell name as given (validated during the
/// parse), and the ask flags it composes with.
pub(super) struct CommandArgs {
    pub(super) log: bool,
    pub(super) no_log: bool,
    pub(super) shell: Option<ShellDialect>,
    pub(super) selection: Selection,
    pub(super) instruction: String,
}

/// Find and parse the `-c` form. `None` — no
/// `-c` stands in the leading-flag region — is
/// the ask route's signal to proceed as an ask;
/// `Some` carries the command form's parse, or
/// the usage error it failed with.
pub(super) fn parse_command_args(args: &[String]) -> Option<Result<CommandArgs, AskParseError>> {
    let mut log = false;
    let mut no_log = false;
    let mut longer = false;
    let mut has_file = false;
    let mut shell: Option<String> = None;
    let mut selection = Selection::default();
    // A question token or unknown flag ends the leading -c scan. Scan
    // past --file to reject a later -c before falling back to the ask parser.
    let mut i = 0;
    loop {
        let arg = args.get(i)?.as_str();
        match arg {
            "-c" => {
                if longer {
                    return Some(Err(AskParseError::LongerConflict("-c")));
                }
                if has_file {
                    return Some(Err(AskParseError::NotWithCommand("--file")));
                }
                break;
            }
            "--file" => {
                match args.get(i + 1).map(String::as_str) {
                    Some("-c") => return Some(Err(AskParseError::NotWithCommand("--file"))),
                    Some(value) if !value.starts_with("--") => {}
                    _ => return None,
                }
                has_file = true;
                i += 2;
            }
            "-a" | "--agent" | "--no-shell" => {
                // No-op: -c never executes, shell is on by default.
                i += 1;
            }
            "--log" => {
                log = true;
                no_log = false;
                i += 1;
            }
            "--no-log" => {
                no_log = true;
                log = false;
                i += 1;
            }
            "--longer" => {
                longer = true;
                i += 1;
            }
            "--provider" | "--model" | "--shell" | "--profile" => {
                let flag: &'static str = match arg {
                    "--provider" => "--provider",
                    "--model" => "--model",
                    "--profile" => "--profile",
                    _ => "--shell",
                };
                let value = match args.get(i + 1) {
                    Some(value) if !value.starts_with("--") => value.clone(),
                    _ => return Some(Err(AskParseError::MissingValue(flag))),
                };
                match arg {
                    "--provider" => selection.provider = Some(value),
                    "--model" => selection.model = Some(value),
                    "--profile" => selection.profile = Some(value),
                    _ => shell = Some(value),
                }
                i += 2;
            }
            _ => return None,
        }
    }
    // Phase 2: the instruction is the one token
    // after `-c`.
    let instruction = match args.get(i + 1) {
        Some(value) if !value.starts_with("--") => value.clone(),
        _ => return Some(Err(AskParseError::MissingValue("-c"))),
    };
    // Phase 3: only flags may follow the
    // instruction.
    let mut j = i + 2;
    while j < args.len() {
        let arg = args[j].as_str();
        match arg {
            "--log" => {
                log = true;
                no_log = false;
                j += 1;
            }
            "--no-log" => {
                no_log = true;
                log = false;
                j += 1;
            }
            "--longer" => {
                return Some(Err(AskParseError::LongerConflict("-c")));
            }
            "--provider" | "--model" | "--shell" | "--profile" => {
                let flag: &'static str = match arg {
                    "--provider" => "--provider",
                    "--model" => "--model",
                    "--profile" => "--profile",
                    _ => "--shell",
                };
                let value = match args.get(j + 1) {
                    Some(value) if !value.starts_with("--") => value.clone(),
                    _ => return Some(Err(AskParseError::MissingValue(flag))),
                };
                match arg {
                    "--provider" => selection.provider = Some(value),
                    "--model" => selection.model = Some(value),
                    "--profile" => selection.profile = Some(value),
                    _ => shell = Some(value),
                }
                j += 2;
            }
            "-a" | "--agent" | "--no-shell" => {
                j += 1;
            }
            "--file" => return Some(Err(AskParseError::NotWithCommand("--file"))),
            _ if arg.starts_with("--") => {
                return Some(Err(AskParseError::UnknownFlag(arg.to_string())));
            }
            _ => return Some(Err(AskParseError::ExtraArgument(arg.to_string()))),
        }
    }
    // The shell name is validated here, in the
    // parse, so an unknown name is a usage error
    // before any configuration is loaded.
    let shell = match shell {
        Some(name) => match parse_shell_dialect(&name) {
            Some(dialect) => Some(dialect),
            None => return Some(Err(AskParseError::UnknownShell(name))),
        },
        None => None,
    };
    selection.shell = Some(false);
    Some(Ok(CommandArgs {
        log,
        no_log,
        shell,
        selection,
        instruction,
    }))
}

/// The command route: resolve the shell by the
/// precedence (explicit `--shell` over the
/// immediate parent over env detection over the
/// platform fallback), refuse a piped document
/// (v1 has no document context for `-c`), and run
/// the generation. Piped stdin is refused only
/// when it carries content — a whitespace-only
/// pipe is no input at all, the ask route's own
/// rule. The parent is only inspected when no
/// explicit shell was given: its answer could
/// not matter then.
pub(super) fn command_route(parsed: CommandArgs, piped: Option<&str>) -> i32 {
    if piped.filter(|text| !text.trim().is_empty()).is_some() {
        eprintln!(
            "gev: piped stdin does not apply to `gev -c` — the \
             instruction is its argument (see `gev --help`)"
        );
        return 2;
    }
    let (dialect, basis) = resolve_command_shell(
        parsed.shell,
        if parsed.shell.is_none() {
            parent_shell()
        } else {
            None
        },
        &env_string,
        cfg!(windows),
    );
    command(&CommandSpec {
        instruction: parsed.instruction,
        selection: parsed.selection,
        log: parsed.log,
        no_log: parsed.no_log,
        dialect,
        basis,
    })
}

/// One command generation, fully specified: the
/// instruction, the invocation-local selection,
/// the log flag, and the resolved shell with its
/// basis.
pub(super) struct CommandSpec {
    pub(super) instruction: String,
    pub(super) selection: Selection,
    pub(super) log: bool,
    pub(super) no_log: bool,
    pub(super) dialect: ShellDialect,
    pub(super) basis: ShellBasis,
}

pub(super) fn command(spec: &CommandSpec) -> i32 {
    let mut prompt = TerminalPrompt::new();
    command_with_prompt(spec, &mut prompt)
}

/// `command` over a given prompt seam — the
/// shape the in-process flow tests drive. The
/// ask's own spine, unchanged: configuration
/// resolution in `prepare`, the A8d freshness
/// gate at the dispatch boundary, then the turn
/// — a bare turn (no document) whose reply is
/// cleaned and printed. The generated text goes
/// to stdout (and, over a real terminal, to the
/// clipboard by the platform's mechanism — the
/// A8h follow-up-2/3 copy); nothing in this path
/// executes it.
fn command_with_prompt(spec: &CommandSpec, prompt: &mut dyn Prompt) -> i32 {
    let Some(ai_path) = gev_ai::paths::config_file_path_with(&env_get, "ai.toml") else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home \
             directory), so no provider configuration can be loaded"
        );
        return 1;
    };
    let state_path: Option<PathBuf> =
        gev_ai::paths::config_file_path_with(&env_get, "state.toml");
    let (cfg, store, log_dir_cfg) =
        match prepare(prompt, &ai_path, state_path.as_deref(), &spec.selection) {
            Ok(triple) => triple,
            Err(code) => return code,
        };
    match dispatch_command_after_prepare(
        &Turn::bare(&spec.instruction),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        spec.log,
        spec.no_log,
        spec.dialect,
        spec.basis,
    ) {
        Ok(answer) => emit_command(&answer, prompt),
        Err(code) => code,
    }
}

/// The `-c` run's last step: the committed reply,
/// cleaned, becomes the printed command — or the
/// run fails. A reply that cleans down to NOTHING
/// (empty, whitespace only, fence only, or think
/// blocks only) is a named generation failure
/// (follow-up 4, aichat's rule via Hana's
/// reference): the note names it, the exit code is
/// 1, stdout stays empty and no clipboard copy is
/// attempted — where the pre-follow-up code
/// printed a bare newline, copied the empty string
/// and exited 0 as if a command had been
/// generated. A real command prints to stdout,
/// then copies over a real terminal (see
/// copy_command_to_clipboard), and exits 0.
pub(super) fn emit_command(answer: &str, prompt: &mut dyn Prompt) -> i32 {
    let text = clean_command_output(answer);
    if text.is_empty() {
        prompt.note("gev: the model returned no command");
        return 1;
    }
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = lock.write_all(text.as_bytes());
    let _ = lock.write_all(b"\n");
    let _ = lock.flush();
    drop(lock);
    // The clipboard copy rides AFTER the stdout
    // write, and only over a real terminal (see
    // copy_command_to_clipboard).
    copy_command_to_clipboard(prompt, &text);
    0
}

/// The command form's dispatch boundary: the
/// same A8d pre-dispatch freshness check as the
/// ask's, then the turn under the command prompt
/// and its own progress line (the shell and its
/// basis, named on stderr — the dialect the user
/// is about to read is never a surprise).
pub(super) fn dispatch_command_after_prepare(
    turn: &Turn,
    cfg: &AiConfig,
    store: Option<Store>,
    log_dir_cfg: Option<&str>,
    log: bool,
    no_log: bool,
    dialect: ShellDialect,
    basis: ShellBasis,
) -> Result<String, i32> {
    let announce = match basis {
        ShellBasis::Fallback => {
            format!("gev: generating command ({}, fallback)…", dialect.prompt_name())
        }
        ShellBasis::Parent => format!(
            "gev: generating command ({}, from parent shell)…",
            dialect.prompt_name()
        ),
        _ => format!("gev: generating command ({})…", dialect.prompt_name()),
    };
    run_turn(
        turn,
        cfg,
        store,
        log_dir_cfg,
        log,
        no_log,
        &announce,
        &command_system_prompt(dialect, basis),
        gev_ai::context::HostPromptKind::CliCommand,
        false,
        false,
        None,
    )
}
