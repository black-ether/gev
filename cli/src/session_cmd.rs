//! `gev session list|resume|delete`: the recorded-session surface over the
//! resumable session directories created by the embedded CLI.
use std::fs;
use std::path::{Path, PathBuf};

use gev_ai::client::AiProviders;
use gev_ai::context::HostPromptKind;
use gev_ai::session::state::{probe_session_lock, read_meta, PersistedMeta};
use gev_ai::session::{Outcome, Session};

use crate::ask::CLI_SYSTEM_PROMPT;
use crate::chat;
use crate::embedded::live::{terminal_width, PlainDisplay};
use crate::prepare::{env_get, prepare_for_backend, shell_scope, PreparedAsk, Selection};
use crate::prompt::TerminalPrompt;
use crate::recording::Setting;

const SESSION_HELP: &str = "\
gev session — recorded conversations

USAGE:
    gev session list
    gev session resume <index|id-prefix> [--profile <name>] [--provider <name>] [--model <id>] [-a]
    gev session delete <index|id-prefix>

    list   show recorded sessions, most recent first
    resume reopen one interactively; the session log appends in place
    delete remove the whole session directory (refused while it is open)
";

#[derive(Clone, Debug)]
pub(crate) struct SessionEntry {
    pub(crate) dir: PathBuf,
    pub(crate) meta: PersistedMeta,
}

impl SessionEntry {
    pub(crate) fn short_id(&self) -> String {
        short_id(&self.meta.session_id)
    }
}

pub(crate) fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn rounds_phrase(n: u64) -> String {
    format!("{n} {}", if n == 1 { "round" } else { "rounds" })
}

fn turns_phrase(n: u64) -> String {
    format!("{n} {}", if n == 1 { "turn" } else { "turns" })
}

fn display_title(meta: &PersistedMeta) -> String {
    match meta
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        Some(title) => title.replace(['\r', '\n'], " "),
        None => "(untitled)".to_string(),
    }
}

fn truncate_title(title: &str, max_chars: usize) -> String {
    if title.chars().count() <= max_chars {
        return title.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = title.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

pub(crate) fn format_entry_line(index: usize, entry: &SessionEntry, width: usize) -> String {
    let prefix = format!("[{index}] {} • ", entry.short_id());
    let suffix = format!(" • {}", rounds_phrase(entry.meta.rounds));
    let fixed = prefix.chars().count() + suffix.chars().count();
    let available = width.saturating_sub(fixed);
    let title = truncate_title(&display_title(&entry.meta), available);
    format!("{prefix}{title}{suffix}")
}

fn configured_log_dir() -> Option<String> {
    let path = gev_ai::paths::config_file_path_with(&env_get, "ai.toml")?;
    AiProviders::load_from(&path).log_dir
}

pub(crate) fn sessions_root() -> Option<PathBuf> {
    let configured = configured_log_dir();
    crate::recording::sessions_root_with(configured.as_deref(), &env_get)
}

/// Scan `root` for session dirs with `meta.json`, reading only the meta
/// sidecars. Corrupt meta is skipped with a warning naming its directory.
/// Entries are ordered by `last_active` descending.
pub(crate) fn load_entries(root: &Path) -> Vec<SessionEntry> {
    let Ok(read_dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let dir = item.path();
        if !dir.is_dir() {
            continue;
        }
        let meta_path = dir.join("meta.json");
        if !meta_path.is_file() {
            continue;
        }
        match read_meta(&meta_path) {
            Ok(meta) => entries.push(SessionEntry { dir, meta }),
            Err(error) => eprintln!(
                "gev: warning: skipping unreadable session metadata in {}: {error}",
                dir.display()
            ),
        }
    }
    entries.sort_by(|a, b| {
        b.meta
            .last_active
            .cmp(&a.meta.last_active)
            .then_with(|| a.meta.session_id.cmp(&b.meta.session_id))
            .then_with(|| a.dir.cmp(&b.dir))
    });
    entries
}

enum Selector {
    Index(usize),
    Prefix(String),
}

fn parse_selector(arg: &str) -> Selector {
    if !arg.is_empty() && arg.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(index) = arg.parse::<usize>() {
            if index > 0 {
                return Selector::Index(index);
            }
        }
    }
    Selector::Prefix(arg.to_string())
}

pub(crate) fn select_entry<'a>(
    entries: &'a [SessionEntry],
    selector: &str,
) -> Result<&'a SessionEntry, String> {
    match parse_selector(selector) {
        Selector::Index(index) => entries.get(index - 1).ok_or_else(|| {
            format!(
                "session index {index} is out of range ({} recorded session{})",
                entries.len(),
                if entries.len() == 1 { "" } else { "s" }
            )
        }),
        Selector::Prefix(prefix) => {
            let matches: Vec<&SessionEntry> = entries
                .iter()
                .filter(|entry| {
                    entry.meta.session_id.starts_with(&prefix)
                        || entry.dir.file_name().is_some_and(|name| {
                            name.as_encoded_bytes().starts_with(prefix.as_bytes())
                        })
                })
                .collect();
            match matches.as_slice() {
                [] => Err(format!("no recorded session matches '{prefix}'")),
                [only] => Ok(only),
                many => {
                    let ids: Vec<String> = many
                        .iter()
                        .map(|entry| entry.meta.session_id.clone())
                        .collect();
                    Err(format!(
                        "session prefix '{prefix}' is ambiguous — matches {}",
                        ids.join(", ")
                    ))
                }
            }
        }
    }
}

fn session_list() -> i32 {
    let root = sessions_root();
    let entries = root.as_deref().map(load_entries).unwrap_or_default();
    if entries.is_empty() {
        eprintln!("no recorded sessions");
        return 0;
    }
    let width = terminal_width();
    for (index, entry) in entries.iter().enumerate() {
        println!("{}", format_entry_line(index + 1, entry, width));
    }
    0
}

struct ResumeArgs {
    selector: String,
    selection: Selection,
}

fn parse_resume_args(args: &[String]) -> Result<ResumeArgs, String> {
    let mut selection = Selection::default();
    let mut selector = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-a" | "--agent" => {
                // No-op alias: shell execution is on by default.
                selection.shell = Some(true);
                i += 1;
            }
            "--no-shell" => {
                selection.shell = Some(false);
                i += 1;
            }
            "--provider" | "--model" | "--profile" => {
                let flag = arg;
                let value = match args.get(i + 1) {
                    Some(value) if !value.starts_with("--") => value.clone(),
                    _ => return Err(format!("{flag} needs a value")),
                };
                match arg {
                    "--provider" => selection.provider = Some(value),
                    "--model" => selection.model = Some(value),
                    "--profile" => selection.profile = Some(value),
                    _ => unreachable!(),
                }
                i += 2;
            }
            "--log" => {
                // Recording is always on for a resumed session.
                i += 1;
            }
            "-c" | "--detach" | "--session" | "--backend" => {
                return Err(format!(
                    "`gev session resume` does not support {arg} — interactive resume is an embedded-only chat loop"
                ));
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unknown flag {arg} for `gev session resume`"));
            }
            _ => {
                if selector.is_some() {
                    return Err(
                        "`gev session resume` takes one session selector and no follow-up argument — follow-ups are read interactively"
                            .to_string(),
                    );
                }
                selector = Some(arg.to_string());
                i += 1;
            }
        }
    }
    let selector = selector.ok_or_else(|| {
        "`gev session resume` needs a session index or ID prefix".to_string()
    })?;
    Ok(ResumeArgs {
        selector,
        selection,
    })
}

fn session_resume(args: &[String]) -> i32 {
    let mut parsed = match parse_resume_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("gev: {error}");
            return 2;
        }
    };
    let root = sessions_root();
    let entries = root.as_deref().map(load_entries).unwrap_or_default();
    let entry = match select_entry(&entries, &parsed.selector) {
        Ok(entry) => entry.clone(),
        Err(error) => {
            eprintln!("gev: {error}");
            return 2;
        }
    };
    let mut session = match Session::resume(&entry.dir) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("gev: {error}");
            return 1;
        }
    };
    let Some(ai_path) = gev_ai::paths::config_file_path_with(&env_get, "ai.toml") else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home directory), \
             so no provider configuration can be loaded"
        );
        return 1;
    };
    // Continue under the profile the session was built with,
    // unless the user explicitly selects another one. Provider and
    // model overrides still apply on top of that profile.
    if parsed.selection.profile.is_none() {
        if let Some(profile) = session.last_profile() {
            parsed.selection.profile = Some(profile.to_string());
        }
    }
    let state_path = gev_ai::paths::config_file_path_with(&env_get, "state.toml");
    let mut prompt = TerminalPrompt::new();
    let mut prepared = match prepare_for_backend(
        &mut prompt,
        &ai_path,
        state_path.as_deref(),
        &parsed.selection,
    ) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    // A resumed session keeps the shell environment rules it started with,
    // even if the profile's allowlist changed since the session was recorded.
    apply_resumed_shell_rules(&session, &mut prepared);
    use crate::prepare::shell_scope::ShellPreparation;
    let (shell, scope) = match shell_scope::prepare(&prepared, &ai_path, state_path.as_deref()) {
        Ok(ShellPreparation::Disabled) => (false, None),
        Ok(ShellPreparation::Enabled(scope)) => (true, scope),
        Err(error) => {
            eprintln!("gev: {error}");
            return 1;
        }
    };
    let schedule_enabled = parsed.selection.shell != Some(false) && prepared.config.schedule_tool;
    let schedule = schedule_enabled
        .then(|| crate::daemon::schedule_submitter(&ai_path, &prepared.config, scope.as_ref()));
    let agents = crate::agents_md::load(prepared.config.agents_md);
    let system_prompt = crate::agents_md::system_prompt(CLI_SYSTEM_PROMPT, &agents);
    install_session_context(&mut session, &prepared, &system_prompt);
    let logger = crate::recording::attach_existing(&mut session, &entry.dir);
    if let Some(logger) = &logger {
        if !agents.files.is_empty() {
            logger.agents_md_loaded(agents.recording_json());
        }
    }
    print_resume_header(&session, &entry, &prepared);
    if !prepared.config.quiet {
        if let Some(line) = agents.announce_line() {
            eprintln!("{line}");
        }
    }

    let interrupt = chat::LoopInterrupt::install();
    let latch = interrupt.latch();
    let read = || chat::read_terminal_line("> ", latch);
    let code = chat::run_shell_loop(
        Some(session),
        prepared.config.clone(),
        prepared.store.clone(),
        &system_prompt,
        Setting::Off,
        shell,
        scope,
        schedule,
        None,
        None,
        false,
        false,
        None,
        latch,
        read,
    );
    if let Some(logger) = logger {
        logger.session_end();
    }
    code
}

fn apply_resumed_shell_rules(session: &Session, prepared: &mut PreparedAsk) {
    if let Some(allow) = session.shell_env_allow() {
        prepared.config.shell_env_allow = allow.to_vec();
    }
}

fn install_session_context(session: &mut Session, prepared: &PreparedAsk, system_prompt: &str) {
    session.set_config(prepared.config.clone());
    session.set_host_prompt(system_prompt.to_string(), HostPromptKind::Cli);
    if let Some(store) = prepared.store.clone() {
        session.attach_store(store);
    }
}

fn print_resume_header(session: &Session, entry: &SessionEntry, prepared: &PreparedAsk) {
    let short = short_id(session.id());
    let title = session
        .title()
        .filter(|title| !title.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| short.clone());
    let provider = session
        .last_provider()
        .or(entry.meta.last_provider.as_deref())
        .unwrap_or(prepared.config.provider_name.as_str())
        .to_string();
    let model = session
        .last_model()
        .or(entry.meta.last_model.as_deref())
        .unwrap_or(prepared.config.model.as_str())
        .to_string();
    eprintln!("{title}");
    eprintln!(
        "{provider} | {model} · {} · {}",
        rounds_phrase(session.rounds()),
        turns_phrase(session.turn_seq())
    );
    if let Some(line) = resuming_with_line(
        &provider,
        &model,
        session.last_profile(),
        &prepared.config.provider_name,
        &prepared.config.model,
        &prepared.config.profile_name,
    ) {
        eprintln!("{line}");
    }
    if let Some(answer) = session.last_answer() {
        let _ = chat::write_answer(answer, false);
    }
    if let Some(summary) = session.last_turn_summary().cloned() {
        let mut display = PlainDisplay::new(&provider, &model, prepared.config.context_window);
        display.set_turn_summary(prepared.config.turn_summary);
        display.set_edit_diff(prepared.config.edit_diff);
        for line in display.observe_outcome(&Outcome::TurnSummary(summary)) {
            eprintln!("{line}");
        }
    }
}

/// The header names the session's last provider/model; when resume
/// resolved something different (current assignment, an explicit
/// override, a profile whose provider/model changed), say so up
/// front instead of letting the first turn's announce surprise.
fn resuming_with_line(
    last_provider: &str,
    last_model: &str,
    last_profile: Option<&str>,
    provider: &str,
    model: &str,
    profile: &str,
) -> Option<String> {
    let profile_differs = last_profile.is_some_and(|last| last != profile);
    if last_provider == provider && last_model == model && !profile_differs {
        return None;
    }
    Some(format!(
        "resuming with {provider} | {model} (profile {profile})"
    ))
}

fn session_delete(args: &[String]) -> i32 {
    if args.len() != 1 || args[0].starts_with('-') {
        eprintln!("gev: `gev session delete` takes one session index or ID prefix");
        return 2;
    }
    let root = sessions_root();
    let entries = root.as_deref().map(load_entries).unwrap_or_default();
    let entry = match select_entry(&entries, &args[0]) {
        Ok(entry) => entry.clone(),
        Err(error) => {
            eprintln!("gev: {error}");
            return 2;
        }
    };
    let short = entry.short_id();
    let title = display_title(&entry.meta);
    if let Err(error) = probe_session_lock(&entry.dir, &entry.meta.session_id) {
        eprintln!("gev: {error}");
        return 1;
    }
    match fs::remove_dir_all(&entry.dir) {
        Ok(()) => {
            eprintln!("gev: deleted {short} — {title}");
            0
        }
        Err(error) => {
            eprintln!(
                "gev: could not delete session {short} ({title}) from {}: {error}",
                entry.dir.display()
            );
            1
        }
    }
}

pub(crate) fn session_command(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => {
            eprint!("{SESSION_HELP}");
            2
        }
        Some("--help" | "-h") if args.len() == 1 => {
            print!("{SESSION_HELP}");
            0
        }
        Some("list") if args.len() == 1 => session_list(),
        Some("resume") => session_resume(&args[1..]),
        Some("delete") => session_delete(&args[1..]),
        _ => {
            eprint!("{SESSION_HELP}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, title: Option<&str>, rounds: u64, last_active: &str) -> SessionEntry {
        SessionEntry {
            dir: PathBuf::from(format!("/fixture/{id}")),
            meta: PersistedMeta {
                session_id: id.to_string(),
                title: title.map(str::to_string),
                rounds,
                turns: rounds,
                created: "2026-12-27T00:00:00.000Z".into(),
                last_active: last_active.into(),
                last_provider: Some("P".into()),
                last_model: Some("M".into()),
                job: gev_ai::session::state::PersistedJobMeta::default(),
            },
        }
    }

    #[test]
    fn list_line_formats_index_short_id_title_and_rounds() {
        let e1 = entry("18f502fb00000000", Some("what's anthropic stock price now"), 1, "2026-12-27T01:00:00.000Z");
        assert_eq!(
            format_entry_line(1, &e1, 80),
            "[1] 18f502fb • what's anthropic stock price now • 1 round"
        );
        let e2 = entry("2222222233333333", None, 2, "2026-12-27T02:00:00.000Z");
        assert_eq!(
            format_entry_line(2, &e2, 80),
            "[2] 22222222 • (untitled) • 2 rounds"
        );
    }

    #[test]
    fn list_line_truncates_title_to_width_with_ellipsis() {
        let long = "a".repeat(200);
        let e = entry("abcdef1234567890", Some(&long), 1, "2026-12-27T01:00:00.000Z");
        let line = format_entry_line(1, &e, 60);
        assert_eq!(line.chars().count(), 60);
        assert!(line.contains('…'));
        assert!(line.ends_with(" • 1 round"));
    }

    #[test]
    fn resuming_with_line_only_when_resolved_differs() {
        assert_eq!(
            resuming_with_line("Gemini", "m1", None, "Gemini", "m1", "default"),
            None
        );
        assert_eq!(
            resuming_with_line("Gemini", "m1", Some("quiet"), "Gemini", "m1", "quiet"),
            None
        );
        assert_eq!(
            resuming_with_line(
                "Gemini",
                "models/gemini-3.5-flash-lite",
                None,
                "OpenRouter",
                "openrouter/free",
                "default"
            )
            .as_deref(),
            Some("resuming with OpenRouter | openrouter/free (profile default)")
        );
        assert_eq!(
            resuming_with_line("Gemini", "m1", Some("quiet"), "Gemini", "m1", "default")
                .as_deref(),
            Some("resuming with Gemini | m1 (profile default)")
        );
    }

    #[test]
    fn selector_resolves_index_and_prefix_and_refuses_bad_matches() {
        let mut entries = vec![
            entry("18f502fb00000000", Some("first"), 1, "2026-12-27T01:00:00.000Z"),
            entry("18f5beef00000000", Some("second"), 2, "2026-12-27T02:00:00.000Z"),
            entry("abcdef1200000000", Some("third"), 1, "2026-12-27T03:00:00.000Z"),
        ];
        entries[0].dir = PathBuf::from("/fixture/20261225-051643-18f502fb00000000");
        entries[1].dir = PathBuf::from("/fixture/20261225-051744-18f5beef00000000");
        assert_eq!(select_entry(&entries, "1").unwrap().meta.session_id, "18f502fb00000000");
        assert_eq!(select_entry(&entries, "abc").unwrap().meta.session_id, "abcdef1200000000");
        assert_eq!(
            select_entry(&entries, "20261225-051643").unwrap().meta.session_id,
            "18f502fb00000000"
        );
        assert!(select_entry(&entries, "18f5").unwrap_err().contains("ambiguous"));
        assert!(select_entry(&entries, "20261225-05").unwrap_err().contains("ambiguous"));
        assert!(select_entry(&entries, "ffff").unwrap_err().contains("no recorded session"));
        assert!(select_entry(&entries, "4").unwrap_err().contains("out of range"));
        assert!(select_entry(&entries, "0").unwrap_err().contains("no recorded session"));
    }
    #[test]
    fn resumed_session_shell_rules_override_later_profile_allowlist() {
        use gev_ai::client::{AiConfig, AiProviders};
        let mut session = Session::new();
        let mut started = AiConfig::default();
        started.shell_env_allow = vec!["GITHUB_TOKEN".to_string()];
        session.set_config(started);
        let prepared = PreparedAsk {
            config: {
                let mut cfg = AiProviders::from_toml_str("").resolve(None, None).unwrap();
                cfg.shell_env_allow = vec!["OTHER_TOKEN".to_string()];
                cfg
            },
            store: None,
            log_dir: None,
        };
        let mut prepared = prepared;
        apply_resumed_shell_rules(&session, &mut prepared);
        assert_eq!(
            prepared.config.shell_env_allow,
            vec!["GITHUB_TOKEN".to_string()]
        );
    }

}
