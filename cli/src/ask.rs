use std::io::Write;
use std::path::PathBuf;

use gev_ai::client::{AiConfig, AiProviders};
use gev_ai::retrieval::HostDocument;
use gev_ai::session::Session;

use crate::daemon;
use crate::document::{build_file_document, EmptyDoc, SnapshotDoc};
use crate::prepare::{dispatch_after_prepare, env_get, prepare_for_backend, Selection};
use crate::prompt::{Prompt, TerminalPrompt};
use crate::session_driver::{self, LogSetting};
use crate::setup::Store;
use crate::VERSION;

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
    let result = if spec.backend == daemon::Backend::Daemon {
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
        let session = spec.session.as_ref().map(|value| {
            if value == "new" {
                daemon::SessionSel::create()
            } else {
                daemon::SessionSel::resume(value.clone())
            }
        });
        daemon::ask(
            &turn,
            &spec.selection,
            CLI_SYSTEM_PROMPT,
            &ai_path,
            spec.log,
            log_dir_cfg.as_deref(),
            session,
            spec.detach,
        )
    } else {
        let (cfg, store, log_dir_cfg) = match prepare_for_backend(
            prompt,
            &ai_path,
            state_path.as_deref(),
            &spec.selection,
        ) {
            Ok(triple) => triple,
            Err(code) => return code,
        };
        dispatch_after_prepare(
            &turn,
            &cfg,
            store,
            log_dir_cfg.as_deref(),
            spec.log,
            &ai_path,
            state_path.as_deref(),
            &spec.selection,
        )
    };
    match result {
        Ok(answer) => {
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
/// descriptor the logger records, and the
/// document NEED fetches serve from (`None` —
/// the empty document — for a document-free ask).
/// The first user message is computed at send
/// time from the resolved configuration's
/// context policy (contract C9): the bare
/// question, or the document's policy assembly.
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

/// The CLI's own system prompt: its content, owned
/// here, never the editor's document-protocol core
/// (`gev_ai::context::system_content` — neither
/// called nor changed by this package). Empty for
/// now, by Jojo's directive: a document-free
/// question needs no system instructions, and a
/// blank prompt is the honest starting point. The
/// session is handed it through gev-ai's
/// host-prompt substitution
/// (`Session::set_system_prompt`), so it — not the
/// editor's core — is what reaches the wire.
pub(super) const CLI_SYSTEM_PROMPT: &str = "";

/// Attach the existing research logger in the process executing the turn.
pub(super) fn attach_cli_logger(session: &mut Session, logging: &LogSetting) -> Option<String> {
    let (dir, label) = match logging {
        LogSetting::Off => return None,
        LogSetting::MissingDirectory => return Some(
            "gev: --log: no log directory could be resolved (set log_dir in ai.toml, GEV_AI_LOG_DIR, or a home directory for ~/.gev/sessions) — asking without logging".into()
        ),
        LogSetting::Directory { path, label } => (path, label),
    };
    // The bootstrap itself — create, scrub-secret
    // registration, the session_start record — is the
    // shared gev-ai helper (PG1); this host keeps only
    // its LogSetting resolution and its failure wording.
    // The key resolution lives inside the closure: it
    // runs only after the logger has been created, so
    // an uncreatable log directory causes no credential
    // access at all (E1).
    let Some(logger) = gev_ai::ailog::bootstrap_logger(dir, session.id(), || {
        let cfg = session.config().expect("the driver installs a config");
        let key = gev_ai::client::resolve_key_live(
            cfg,
            session.credential_store().map(|store| &**store),
        )
        .into_key();
        let record = gev_ai::ailog::session_start_record(
            cfg,
            VERSION,
            key.is_some(),
            label,
            serde_json::json!({"host": "gev-cli", "title": session.title()}),
        );
        (vec![key], record)
    }) else {
        return Some(format!("gev: --log: the log directory {label} could not be created — asking without logging"));
    };
    if let Err(refusal) = session.attach_logger(logger) {
        return Some(format!(
            "gev: --log: the research logger could not be attached ({refusal}) — asking without logging"
        ));
    }
    None
}

pub(super) fn run_turn(
    turn: &Turn,
    cfg: &AiConfig,
    store: Option<Store>,
    log_dir_cfg: Option<&str>,
    log: bool,
    announce: &str,
    system_prompt: &str,
    kind: gev_ai::context::HostPromptKind,
) -> Result<String, i32> {
    eprintln!("{announce}");
    let logging = LogSetting::resolve(log, log_dir_cfg).unwrap_or_else(|error| {
        eprintln!("gev: --log: {error} — asking without logging");
        LogSetting::Off
    });
    let doc: &dyn HostDocument = match &turn.doc {
        Some(doc) => doc,
        None => &EmptyDoc,
    };
    let mut driver = session_driver::Driver::new(cfg.clone(), store, system_prompt, kind);
    let mut output = session_driver::Output::default();
    driver.drive(
        &turn.question,
        turn.first_message(cfg.context_policy),
        &turn.target,
        doc,
        &logging,
        || false,
        |event| {
            output.apply(event);
            true
        },
    );
    output.finish()
}
