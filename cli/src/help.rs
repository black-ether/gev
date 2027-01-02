//! The `gev --help` and `gev --help-all` pages.
//!
//! Layout is defined once as structured rows and rendered either plain or
//! with ANSI styling, so piped help is plain text and the visible layout is
//! byte-identical to terminal output with the styling removed.

use std::ffi::OsStr;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GREEN_BOLD: &str = "\x1b[1;32m";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Main,
    All,
}

enum Line {
    Blank,
    Plain(&'static str),
    Header(&'static str),
    Row {
        prefix: &'static str,
        left: &'static str,
        desc: Option<&'static str>,
        bold: bool,
    },
}

use Line::{Blank, Header, Plain, Row};

const MAIN: &[Line] = &[
    Plain("gev — AI, right in your terminal"),
    Blank,
    Header("USAGE"),
    Row { prefix: "    ", left: "gev \"question\"", desc: Some("ask"), bold: true },
    Row { prefix: "    ", left: "gev -a \"task\"", desc: Some("ask, with shell execution"), bold: true },
    Row { prefix: "    ", left: "gev -c \"instruction\"", desc: Some("print a shell command for it"), bold: true },
    Row { prefix: "    ", left: "gev --file <path> \"…\"", desc: Some("ask about a file"), bold: true },
    Row { prefix: "    ", left: "… | gev \"question\"", desc: Some("ask about piped text"), bold: true },
    Row { prefix: "    ", left: "gev pro", desc: Some("agent session, keep asking"), bold: true },
    Row { prefix: "    ", left: "gev pro \"task\"", desc: Some("start with that task"), bold: true },
    Blank,
    Header("EDIT"),
    Row { prefix: "    ", left: "gev open <path>", desc: Some("open in the editor"), bold: true },
    Row { prefix: "    ", left: "gev new <path>", desc: Some("create and edit a new file"), bold: true },
    Blank,
    Header("CONFIGURE"),
    Row { prefix: "    ", left: "gev model", desc: Some("provider and model settings"), bold: true },
    Row { prefix: "    ", left: "gev profile", desc: Some("named configuration profiles"), bold: true },
    Row { prefix: "    ", left: "gev config", desc: Some("settings page; list, set, unset"), bold: true },
    Row { prefix: "    ", left: "gev ext", desc: Some("extensions"), bold: true },
    Blank,
    Header("OPTIONS"),
    Row { prefix: "    ", left: "--provider <name>", desc: Some("use one provider, this once"), bold: true },
    Row { prefix: "    ", left: "--model <id>", desc: Some("use one model, this once"), bold: true },
    Row { prefix: "    ", left: "--profile <name>", desc: Some("use one profile, this once"), bold: true },
    Row { prefix: "    ", left: "--version", desc: Some("show version"), bold: true },
    Row { prefix: "    ", left: "--update", desc: Some("install a verified release"), bold: true },
    Blank,
    Row { prefix: "Config:  ", left: "~/.config/gev/ai.toml", desc: None, bold: false },
    Row { prefix: "More:    ", left: "gev --help-all", desc: Some("daemon, sessions, logging, exit codes"), bold: true },
];

const ALL: &[Line] = &[
    Plain("gev — advanced"),
    Blank,
    Header("SESSIONS"),
    Row { prefix: "    ", left: "gev pro", desc: Some("agent session, keep asking"), bold: true },
    Row { prefix: "    ", left: "gev pro \"task\"", desc: Some("start with that task"), bold: true },
    Row { prefix: "    ", left: "gev session list", desc: Some("list recorded sessions"), bold: true },
    Row { prefix: "    ", left: "gev session resume <id>", desc: Some("resume a recorded session"), bold: true },
    Row { prefix: "    ", left: "gev session delete <id>", desc: Some("delete a recorded session"), bold: true },
    Row { prefix: "    ", left: "gev --session new \"…\"", desc: Some("start a daemon-retained conversation"), bold: true },
    Row { prefix: "    ", left: "gev --session <id> \"…\"", desc: Some("continue it (id printed on stderr)"), bold: true },
    Row { prefix: "    ", left: "gev --close-session <id>", desc: Some("end it"), bold: true },
    Blank,
    Header("DAEMON"),
    Row { prefix: "    ", left: "gev daemon start|stop|restart|status|logs", desc: None, bold: true },
    Row { prefix: "    ", left: "gev jobs", desc: Some("list jobs and their latest results"), bold: true },
    Row { prefix: "    ", left: "gev jobs add --in <delay> --sound tada", desc: None, bold: true },
    Row { prefix: "    ", left: "gev jobs add --in <delay> --run <command>", desc: None, bold: true },
    Row { prefix: "    ", left: "gev jobs add --every <interval> --run <command>", desc: None, bold: true },
    Plain("    Add --max-runs <count> to limit a repeating job."),
    Row { prefix: "    ", left: "gev jobs cancel <id>", desc: Some("cancel a job or stop it from repeating"), bold: true },
    Row { prefix: "    ", left: "gev notify <title> <body>", desc: Some("request a desktop notification"), bold: true },
    Row { prefix: "    ", left: "gev --serve-ai", desc: Some("serve daemon asks in the foreground"), bold: true },
    Row { prefix: "    ", left: "gev --detach \"…\"", desc: Some("ask as a daemon-owned execution"), bold: true },
    Row { prefix: "    ", left: "gev --attach <turn>", desc: Some("follow a detached execution"), bold: true },
    Row { prefix: "    ", left: "gev --cancel-turn <turn>", desc: Some("end a detached execution"), bold: true },
    Blank,
    Plain("    The daemon uses its own proxy environment and config."),
    Plain("    Restart it to pick up new settings."),
    Blank,
    Header("SHELL EXECUTION"),
    Row { prefix: "    ", left: "gev --no-shell \"question\"", desc: Some("chat only, no shell execution"), bold: true },
    Row { prefix: "    ", left: "gev -c \"instruction\"", desc: Some("print a command, run nothing"), bold: true },
    Row { prefix: "    ", left: "gev -c --shell <name> \"…\"", desc: Some("print it in that shell dialect"), bold: true },
    Blank,
    Plain("    Shell execution is on by default; the model may run"),
    Plain("    commands to answer. --no-shell opts out for one ask;"),
    Plain("    a profile may opt out standingly (gev profile)."),
    Plain("    -a/--agent is accepted and does nothing."),
    Blank,
    Header("OUTPUT"),
    Row { prefix: "    ", left: "gev --raw \"…\"", desc: Some("print the answer unrendered"), bold: true },
    Row { prefix: "    ", left: "gev --markdown \"…\"", desc: Some("force markdown rendering"), bold: true },
    Row { prefix: "    ", left: "gev --quiet \"…\"", desc: Some("answer only, one receipt line on stderr"), bold: true },
    Row { prefix: "    ", left: "gev --no-quiet \"…\"", desc: Some("force ordinary output"), bold: true },
    Blank,
    Plain("    Answers render as markdown on a terminal by default;"),
    Plain("    piped or redirected output is always raw."),
    Blank,
    Header("LOGGING"),
    Row { prefix: "    ", left: "gev --log \"question\"", desc: Some("force recording this ask"), bold: true },
    Row { prefix: "    ", left: "gev --no-log \"question\"", desc: Some("skip recording this ask"), bold: true },
    Blank,
    Plain("    Asks record by default from the profile's recording setting;"),
    Plain("    --log and --no-log override for one ask."),
    Plain("    Recordings: ~/.gev/sessions (GEV_AI_LOG_DIR overrides)."),
    Blank,
    Header("CONFIG"),
    Row { prefix: "    ", left: "gev config", desc: Some("open the interactive settings page"), bold: true },
    Row { prefix: "    ", left: "gev config list", desc: Some("list effective settings"), bold: true },
    Row { prefix: "    ", left: "gev config set <key> <value>", desc: Some("change one setting"), bold: true },
    Row { prefix: "    ", left: "gev config unset <key>", desc: Some("reset one setting"), bold: true },
    Row { prefix: "    ", left: "~/.config/gev/ai.toml", desc: Some("providers and models"), bold: false },
    Row { prefix: "    ", left: "~/.config/gev/profiles/", desc: Some("named profiles"), bold: false },
    Row { prefix: "    ", left: "GEV_CONFIG_DIR", desc: Some("overrides the config directory"), bold: false },
    Blank,
    Header("SOUND"),
    Row { prefix: "    ", left: "gev --sfx \"…\"", desc: Some("sound effects on (saved)"), bold: true },
    Row { prefix: "    ", left: "gev --no-sfx \"…\"", desc: Some("sound effects off (saved)"), bold: true },
    Blank,
    Plain("    Typing while commands run, a tada on the final answer,"),
    Plain("    an error tone on failure. Off by default; the flag"),
    Plain("    saves the choice to ai.toml (sfx = \"on\" | \"off\")."),
    Blank,
    Header("MAINTENANCE"),
    Row { prefix: "    ", left: "gev --update", desc: Some("install a verified release"), bold: true },
    Row { prefix: "    ", left: "gev --rollback", desc: Some("restore the previous version"), bold: true },
    Row { prefix: "    ", left: "gev --version", desc: Some("show version"), bold: true },
    Blank,
    Header("EXIT CODES"),
    Plain("    0 success · 1 failure · 2 usage error"),
    Plain("    3 unconfirmed shell shutdown · 130 interrupted"),
];

fn render_line(line: &Line, desc_col: usize, color: bool) -> String {
    match line {
        Blank => String::new(),
        Plain(text) => (*text).to_string(),
        Header(text) => {
            if color {
                format!("{GREEN_BOLD}{text}{RESET}")
            } else {
                (*text).to_string()
            }
        }
        Row { prefix, left, desc, bold } => {
            let mut out = String::from(*prefix);
            if *bold && color {
                out.push_str(BOLD);
                out.push_str(left);
                out.push_str(RESET);
            } else {
                out.push_str(left);
            }
            if let Some(desc) = desc {
                let used = prefix.chars().count() + left.chars().count();
                for _ in 0..desc_col.saturating_sub(used) {
                    out.push(' ');
                }
                out.push_str(desc);
            }
            out
        }
    }
}

fn render_page(lines: &[Line], desc_col: usize, color: bool) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(&render_line(line, desc_col, color));
        out.push('\n');
    }
    out
}

pub(crate) fn render(page: Page, color: bool) -> String {
    match page {
        Page::Main => render_page(MAIN, 30, color),
        Page::All => render_page(ALL, 34, color),
    }
}

pub(crate) fn color_enabled(
    no_color_flag: bool,
    stream_is_terminal: bool,
    no_color_env: Option<&OsStr>,
) -> bool {
    stream_is_terminal
        && !no_color_flag
        && no_color_env.is_none_or(OsStr::is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn plain_and_styled_pages_have_identical_layout() {
        for page in [Page::Main, Page::All] {
            let plain = render(page, false);
            let styled = render(page, true);
            assert_eq!(strip_ansi(&styled), plain, "page {page:?}");
            assert!(!plain.contains('\x1b'));
            assert!(styled.contains("\x1b[1;32m"));
            assert!(styled.contains("\x1b[1m"));
        }
    }

    #[test]
    fn styling_is_limited_to_headers_and_command_columns() {
        let main = render(Page::Main, true);
        assert!(main.contains("\x1b[1;32mUSAGE\x1b[0m"));
        assert!(main.contains("\x1b[1mgev \"question\"\x1b[0m"));
        assert!(main.contains("\x1b[1mgev --help-all\x1b[0m"));
        assert!(main.contains("Config:  ~/.config/gev/ai.toml\n"));
        assert!(main.contains("ask\n"));
        let all = render(Page::All, true);
        assert!(all.contains("\x1b[1;32mSESSIONS\x1b[0m"));
        assert!(all.contains("\x1b[1mgev session list\x1b[0m"));
        assert!(all.contains("\n    ~/.config/gev/ai.toml"));
        assert!(!all.contains("\x1b[1m~/.config/gev/ai.toml"));
        assert!(!all.contains("\x1b[1m0 success"));
    }

    #[test]
    fn color_requires_a_terminal_and_no_opt_out() {
        assert!(color_enabled(false, true, None));
        assert!(color_enabled(false, true, Some(OsStr::new(""))));
        assert!(!color_enabled(false, false, None));
        assert!(!color_enabled(true, true, None));
        assert!(!color_enabled(false, true, Some(OsStr::new("1"))));
    }
}
