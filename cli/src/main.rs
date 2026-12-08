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
//! per R3.2, with the conventional `--` delimiter
//! as the override), plus `--help`, `--version`.
//! Document-free questions only, over EXISTING
//! configuration and stored credentials. First-run
//! setup is A8b, companion delegation (`open`/`new`)
//! is A8c, the `config` surface is A8e, pipes and
//! `--file` are A8f — those routes are usage errors
//! here that name their checkpoint, never prompts
//! and never silent stubs.
//!
//! Output contract: stdout carries ONLY the
//! committed Final answer (buffered — no streamed
//! deltas, no NEED protocol text); progress,
//! notices and errors go to stderr. Exit codes:
//! 0 success, 1 runtime failure (refusals, network),
//! 2 usage error, 130 interrupted.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gev_ai::client::{AiConfig, AiProviders, ChatMessage};
use gev_ai::retrieval::HostDocument;
use gev_ai::session::{AnswerDisposition, Outcome, Refusal, SendOutcome, Session};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
gev — ask a question, answered by your configured AI provider

USAGE:
    gev \"question\"          ask (a path-like argument is rejected — see below)
    gev -- \"question\"       ask, with the path check bypassed
    gev --help              this help
    gev --version           print the version

The question is answered by the provider configured in
~/.config/gev/ai.toml — the same configuration, state and
credential store gev-editor uses. The answer is printed to
stdout; progress and errors go to stderr.

A single argument that looks like a file path (it contains a
path separator, ends in a known source-file extension, or
names an existing file) is rejected with a usage error, so a
mistyped path never becomes an API request: open it with
`gev open <path>` (arrives in A8c; until then use gev-editor
directly). To ask about a path-like string anyway, put it
after the `--` delimiter: `gev -- \"what does foo.rs do?\"`.

EXIT CODES: 0 success · 1 failure (refusal, network) · 2 usage error · 130 interrupted
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    ExitCode::from(run(&args) as u8)
}

/// The whole routing decision, returning the
/// process exit code. Split from `main` so the
/// shape rules are unit-testable without a process.
fn run(args: &[String]) -> i32 {
    // (1) --help / --version as sole arguments.
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        print!("{HELP}");
        return 0;
    }
    if args.len() == 1 && args[0] == "--version" {
        println!("gev {VERSION}");
        return 0;
    }
    if args.is_empty() {
        eprint!("{HELP}");
        return 2;
    }

    let first = args[0].as_str();
    match first {
        // (2) The exact first-token verbs. There is
        // no `ask` verb (Jojo's correction, A8a.1):
        // `gev "question"` is the only direct AI
        // invocation form, and the `--` delimiter
        // below is the override for a question that
        // would trip the path-like check.
        "open" | "new" => {
            eprintln!(
                "gev: `gev {first}` is not available in this build — companion \
                 delegation arrives in A8c. Until then, run gev-editor directly."
            );
            2
        }
        "config" => {
            eprintln!(
                "gev: `gev config` is not available in this build — the \
                 configuration surface arrives in A8e. Until then, manage \
                 providers in gev-editor."
            );
            2
        }
        // (3) `--` terminator: everything after it
        // joins as the question text and bypasses
        // the path-like check — the one override
        // for a question that would otherwise be
        // rejected as path-like.
        "--" => {
            let Some(question) = question_after_delimiter(&args[1..]) else {
                eprintln!("gev: usage: gev -- \"question\"");
                return 2;
            };
            ask(&question)
        }
        // (4) Any other `--` flag is a usage error
        // in this checkpoint (the ask-route flags
        // are recognised from A8f).
        _ if first.starts_with("--") => {
            eprintln!("gev: unknown flag {first} (see `gev --help`)");
            2
        }
        // (5) The implicit ask, shape-checked.
        _ => {
            if args.iter().any(|a| a.starts_with("--")) {
                eprintln!(
                    "gev: flags are not recognised on the implicit ask route \
                     yet (see `gev --help`)"
                );
                return 2;
            }
            if let Some(input) = path_like_input(args) {
                eprintln!(
                    "gev: {input} looks like a file path — open it with \
                     `gev open <path>`, or, to ask about it, put it after \
                     the delimiter: `gev -- \"…\"`"
                );
                return 2;
            }
            ask(&args.join(" "))
        }
    }
}

/// The question behind the `--` delimiter: every
/// token after it, joined with single spaces —
/// the text is the question verbatim and is never
/// shape-checked. `None` when nothing follows it.
fn question_after_delimiter(rest: &[String]) -> Option<String> {
    if rest.is_empty() {
        None
    } else {
        Some(rest.join(" "))
    }
}

// ---- The path-like rejection (R3.2) --------------
//
// Local and pure: no config load, no network. A
// mistyped path must never become a paid API
// request, and there is no implicit editor routing
// for it to fall into instead.

/// File extensions the outline support recognises,
/// kept as a small local list in this package
/// (Jojo's A8a.1 note: gev does NOT take an rrg
/// dependency to share this list).
const KNOWN_EXTENSIONS: &[&str] = &[
    "rs", "go", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "c", "h", "cc", "cpp", "cxx",
    "hpp", "java", "rb", "php", "swift", "kt", "kts", "scala", "sh", "bash", "zsh", "ps1",
    "html", "htm", "css", "scss", "less", "md", "markdown", "toml", "json", "yaml", "yml",
    "xml", "lua", "pl", "r", "sql", "hs", "ml", "ex", "exs", "erl", "clj", "dart", "vue",
    "svelte", "zig", "cs", "fs", "fsx", "vb", "bat", "cmd",
];

fn token_is_path_like(token: &str) -> bool {
    if token.contains('/') || token.contains('\\') {
        return true;
    }
    if let Some(ext) = Path::new(token)
        .extension()
        .and_then(|e| e.to_str())
    {
        if KNOWN_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    Path::new(token).exists()
}

/// The input to name in the rejection message,
/// when the implicit-ask tokens are path-like:
/// a single path-like token, or the two-path-token
/// shape (first AND second tokens path-like).
fn path_like_input(tokens: &[String]) -> Option<String> {
    match tokens.len() {
        0 => None,
        1 => {
            if token_is_path_like(&tokens[0]) {
                Some(tokens[0].clone())
            } else {
                None
            }
        }
        _ => {
            if token_is_path_like(&tokens[0]) && token_is_path_like(&tokens[1]) {
                Some(format!("{} {}", tokens[0], tokens[1]))
            } else {
                None
            }
        }
    }
}

// ---- The ask host --------------------------------
//
// The A6h second-host scenario with a real main:
// fresh checked slice load → the one snapshot
// assembly (merged_with_state / resolve_for_use)
// → the provider-driven credential classes → a
// Session over an empty document, driven to the
// end of the turn, rendering only the committed
// Final answer.

struct EmptyDoc;

impl HostDocument for EmptyDoc {
    fn source_lines(&self) -> &[String] {
        &[]
    }

    fn section_entries(&self) -> Vec<gev_ai::retrieval::SectionEntry> {
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

fn env_get(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

/// The checked fresh read of the AI slice (the
/// A7f.2 S3 discipline, mirrored over gev-ai's
/// public surface): the file is absent (the empty
/// slice is the truth), or it reads as UTF-8 and
/// parses through the owner's tolerant per-field
/// read. An I/O failure or invalid UTF-8 is
/// unreliable: the slice's security-relevant
/// contents (definitions, removal blocks) cannot
/// be known, and the ask refuses rather than
/// resolving over stale security state.
fn load_slice_checked(path: &Path) -> Result<gev_ai::aistate::AiSlice, String> {
    use std::io::ErrorKind;
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(gev_ai::aistate::parse_ai(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Ok(gev_ai::aistate::AiSlice::default())
        }
        Err(e) => Err(format!("{e}")),
    }
}

fn refusal_text(refusal: Refusal) -> String {
    match refusal {
        Refusal::NoConfig => "no provider configuration resolved".to_string(),
        Refusal::NoKey => {
            "the selected provider's API key is not available (its environment \
             variable is not set)"
                .to_string()
        }
        Refusal::CredentialAbsent => {
            "the selected provider's stored credential is not in the credential \
             store — add it in gev-editor (first-run setup from gev arrives in A8b)"
                .to_string()
        }
        Refusal::StoreUnavailable => {
            "the credential store is unavailable, so the stored credential \
             cannot be read"
                .to_string()
        }
        Refusal::StoreDenied => "the credential store refused access".to_string(),
        Refusal::StoreCancelled => "credential access was cancelled".to_string(),
        Refusal::StoreIntegrity => {
            "the credential store's data is not trustworthy".to_string()
        }
        Refusal::OriginMismatch => {
            "the provider's endpoint no longer matches the stored credential's \
             bound origin — the credential was withheld and nothing was sent"
                .to_string()
        }
        Refusal::InsecureDestination => {
            "the provider's endpoint is not HTTPS; a stored credential is never \
             sent over plain HTTP"
                .to_string()
        }
        Refusal::NoModel => {
            "the selected provider has no model chosen — pick one in gev-editor"
                .to_string()
        }
        Refusal::SelectedProviderRejected => {
            "the selected provider is blocked and will not be sent to".to_string()
        }
    }
}

fn ask(question: &str) -> i32 {
    let Some(ai_path) = gev_ai::paths::config_file_path_with(&env_get, "ai.toml") else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home \
             directory), so no provider configuration can be loaded"
        );
        return 1;
    };
    if !ai_path.exists() {
        eprintln!(
            "gev: no provider is configured yet (no ai.toml at {}). Configure \
             a provider in gev-editor — first-run setup from gev arrives in A8b.",
            ai_path.display()
        );
        return 1;
    }
    let state_path: Option<PathBuf> =
        gev_ai::paths::config_file_path_with(&env_get, "state.toml");
    let slice = match &state_path {
        Some(path) => match load_slice_checked(path) {
            Ok(slice) => slice,
            Err(reason) => {
                eprintln!(
                    "gev: the AI state file at {} could not be read reliably \
                     ({reason}); refusing to ask over stale security state. \
                     Fix or remove the file, or open gev-editor.",
                    path.display()
                );
                return 1;
            }
        },
        None => gev_ai::aistate::AiSlice::default(),
    };

    let providers = AiProviders::load_from(&ai_path);
    let cfg: AiConfig = providers.resolve_for_use(&slice);

    if let Some(block) = &cfg.selection_block {
        eprintln!(
            "gev: the selected provider '{}' is blocked: {}. Nothing was \
             sent. Repair the provider or select another in gev-editor.",
            block.provider_name, block.reason
        );
        return 1;
    }

    // The installed credential store, when the
    // persisted gevcard policy selects one. A
    // policy that cannot be loaded is a named
    // failure, never a silent keyless send.
    let store = match gev_ai::gevcard::installed_store(&ai_path) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("gev: the credential store policy could not be loaded: {e}");
            return 1;
        }
    };

    eprintln!(
        "gev: asking {} ({})…",
        cfg.provider_name, cfg.model
    );

    let mut session = Session::new();
    session.set_config(cfg.clone());
    if let Some(store) = store {
        session.attach_store(store);
    }
    let target = gev_ai::ailog::TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    };
    let messages = vec![
        ChatMessage::system(gev_ai::context::system_content(&cfg)),
        ChatMessage::user(question.to_string()),
    ];
    // The soft-cap gate: the first send over the
    // cap only arms the warning. A one-shot CLI has
    // no second Enter, so it notes the warning on
    // stderr and sends again — the question the
    // user asked is the confirmation.
    let outcome = match session.send(question, messages.clone(), &target) {
        SendOutcome::CapWarning { est_tokens } => {
            eprintln!(
                "gev: the request is estimated at {est_tokens} tokens, over \
                 the soft cap — sending"
            );
            session.send(question, messages, &target)
        }
        other => other,
    };
    match outcome {
        SendOutcome::Dispatched => {}
        SendOutcome::Refused(refusal) => {
            eprintln!("gev: {}", refusal_text(refusal));
            return 1;
        }
        SendOutcome::CapWarning { .. } => {
            eprintln!("gev: the request is over the soft cap and was not sent");
            return 1;
        }
    }

    // Drive the turn to its end, rendering nothing
    // yet: only a committed Final answer may reach
    // stdout, so the answer is buffered whole.
    let doc = EmptyDoc;
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut pending = String::new();
    let mut committed: Option<String> = None;
    let mut notices: Vec<String> = Vec::new();
    loop {
        let outcomes = session.poll(&doc);
        let mut ended = false;
        for o in outcomes {
            match o {
                Outcome::AnswerDelta(s) => pending.push_str(&s),
                Outcome::AnswerCompleted { disposition, .. } => {
                    if disposition == AnswerDisposition::Final {
                        committed = Some(std::mem::take(&mut pending));
                    } else {
                        pending.clear();
                    }
                }
                Outcome::Notice(text) => notices.push(text),
                Outcome::TurnEnded => ended = true,
                _ => {}
            }
        }
        if ended {
            break;
        }
        if Instant::now() >= deadline {
            eprintln!("gev: the provider did not answer in time");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    match committed {
        Some(answer) => {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            let _ = lock.write_all(answer.as_bytes());
            if !answer.ends_with('\n') {
                let _ = lock.write_all(b"\n");
            }
            let _ = lock.flush();
            0
        }
        None => {
            for notice in &notices {
                eprintln!("gev: {notice}");
            }
            if notices.is_empty() {
                eprintln!("gev: the turn ended without an answer");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_bare_word_is_a_question() {
        assert_eq!(path_like_input(&tokens(&["hello"])), None);
    }

    #[test]
    fn a_single_token_with_a_separator_is_path_like() {
        assert_eq!(
            path_like_input(&tokens(&["src/main.rs"])),
            Some("src/main.rs".to_string())
        );
        assert_eq!(
            path_like_input(&tokens(&["src\\main.rs"])),
            Some("src\\main.rs".to_string())
        );
    }

    #[test]
    fn a_single_token_with_a_known_extension_is_path_like() {
        assert_eq!(
            path_like_input(&tokens(&["notes.md"])),
            Some("notes.md".to_string())
        );
        assert_eq!(
            path_like_input(&tokens(&["main.rs"])),
            Some("main.rs".to_string())
        );
    }

    #[test]
    fn a_single_token_naming_an_existing_file_is_path_like() {
        // Cargo.toml exists in the package root the
        // test runs beside; its extension is also
        // known, so use a directory instead: the
        // package's src dir exists and has no
        // extension.
        assert!(token_is_path_like("src"));
    }

    #[test]
    fn two_path_tokens_are_path_like_but_a_sentence_is_not() {
        assert_eq!(
            path_like_input(&tokens(&["src/a.rs", "src/b.rs"])),
            Some("src/a.rs src/b.rs".to_string())
        );
        assert_eq!(path_like_input(&tokens(&["what", "is", "this"])), None);
        // First token path-like, second not: a
        // question that happens to start with a
        // filename.
        assert_eq!(path_like_input(&tokens(&["main.rs", "explained"])), None);
    }

    #[test]
    fn the_delimiter_takes_the_question_verbatim() {
        // After `--`, even a path-like token is the
        // question text — the delimiter is the one
        // override for the shape check.
        assert_eq!(
            question_after_delimiter(&tokens(&["notes.md"])),
            Some("notes.md".to_string())
        );
        assert_eq!(
            question_after_delimiter(&tokens(&["what", "does", "foo.rs", "do?"])),
            Some("what does foo.rs do?".to_string())
        );
        assert_eq!(question_after_delimiter(&tokens(&[])), None);
    }

    #[test]
    fn there_is_no_ask_verb() {
        // `ask` as a first token is not a verb: it
        // is simply the first word of a question,
        // so it falls to the implicit route (here,
        // a two-token question whose first token is
        // not path-like is a question, not a route).
        assert_eq!(path_like_input(&tokens(&["ask", "me"])), None);
    }

    #[test]
    fn verbs_and_flags_route_as_usage_errors_in_this_checkpoint() {
        assert_eq!(run(&tokens(&["open", "x.rs"])), 2);
        assert_eq!(run(&tokens(&["new", "x.rs"])), 2);
        assert_eq!(run(&tokens(&["config"])), 2);
        assert_eq!(run(&tokens(&["--bogus"])), 2);
        assert_eq!(run(&tokens(&[])), 2);
    }

    #[test]
    fn help_and_version_are_zero() {
        assert_eq!(run(&tokens(&["--help"])), 0);
        assert_eq!(run(&tokens(&["--version"])), 0);
    }
}
