//! `gev` — inline, clickable outline viewer for `rrg`
//! (TUI Step 0 prototype; see `docs/archive/early-development/STEP-0-PLAN.md`).
//!
//! Usage:
//!   gev-editor <file>         open the file's outline in the viewer
//!   gev-editor new <path>     create a new file at <path>: opens
//!                                directly in edit mode on an empty
//!                                buffer (Step 2). If <path> already
//!                                exists, it opens as a completely
//!                                normal view session instead —
//!                                `new` never overwrites. A bare
//!                                path that does not exist is still
//!                                an error, exactly as before: the
//!                                `new` verb is what carries the
//!                                creation intent.
//!   gev-editor --dump <file>  print the collapsed view's rows as
//!                                plain text and exit (the first
//!                                frame, for parity checks
//!                                against `rrg`)
//!   gev-editor --compact <file>
//!                                open (or dump, with `--dump`) in
//!                                compact mode: the root line rows
//!                                (lines belonging to no top-level
//!                                section) are omitted; the `c` key
//!                                toggles the mode live in the viewer
//!   gev-editor --help         print the full help page (usage,
//!                                key bindings, config files,
//!                                supported languages) and exit

use std::io;
use std::process::ExitCode;

use crossterm::ExecutableCommand as _;

use gev::app::{self, Model};
use gev::help;
use gev::outline::{self, LoadError};
use gev::state;
use gev::theme;

/// What the command line asked for, after parsing.
#[derive(Debug, PartialEq)]
enum Parsed {
    /// `--help` (or `-h`) alone: print the help page and exit.
    Help,
    /// Open an existing file (view, or `--dump`).
    Open {
        path: String,
        dump: bool,
        compact: bool,
    },
    /// `new <path>`: create the file if absent, open it
    /// normally if it already exists (the routing decision
    /// itself is `route`).
    New { path: String, compact: bool },
}

/// Parse the arguments (program name already stripped).
/// `Err(())` is a usage error; the caller prints `USAGE`
/// and exits 2.
///
/// The pre-Step-2 grammar is preserved for the open
/// route: `--dump` / `--compact` flags may appear in any
/// position, the first non-flag token is the path, and any
/// further token is a usage error. An unrecognised `--`
/// flag is a usage error too (it used to fall into the
/// path slot and fail as a missing file; erroring here is
/// clearer and is what retired flags such as `--theme`
/// now get). The `new` verb may also appear in any
/// position among the flags, but it takes exactly one
/// path, and combining it with `--dump` (there is no
/// outline to dump for a file that does not exist yet)
/// is a usage error rather than a guess.
fn parse_args(args: &[String]) -> Result<Parsed, ()> {
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        // Print the full help page and exit, without
        // opening a file. The help route is the
        // sole-argument form only: combined with anything
        // else the token is an unrecognised flag or an
        // extra token, and the invocation is a usage
        // error, as before.
        return Ok(Parsed::Help);
    }
    let mut dump = false;
    let mut compact = false;
    let mut create = false;
    let mut path: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--dump" => dump = true,
            "--compact" => compact = true,
            "new" if !create => create = true,
            _ if arg.starts_with("--") => return Err(()),
            _ if path.is_none() => path = Some(arg.clone()),
            _ => return Err(()),
        }
    }
    let Some(path) = path else {
        return Err(());
    };
    if create {
        if dump {
            return Err(());
        }
        Ok(Parsed::New { path, compact })
    } else {
        Ok(Parsed::Open { path, dump, compact })
    }
}

/// The effective route for a parsed invocation: a `new`
/// request for a path that already exists is a plain open
/// (byte-untouched, view mode); only an absent path starts
/// a create session.
#[derive(Debug, PartialEq)]
enum Route {
    Open,
    Create,
}

fn route(parsed: &Parsed) -> Route {
    match parsed {
        Parsed::New { path, .. } if !std::path::Path::new(path).exists() => Route::Create,
        _ => Route::Open,
    }
}

fn main() -> ExitCode {
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!(
                "{}\ntry gev-editor --help for the full help page",
                help::USAGE
            );
            return ExitCode::from(2);
        }
    };
    if parsed == Parsed::Help {
        print!("{}", help::help_text());
        return ExitCode::SUCCESS;
    }
    // The theme is loaded once, here at startup, and
    // threaded into the viewer; `--dump` ignores it (its
    // output is plain text, byte-identical either way).
    let loaded_theme = theme::load();
    let (path, dump, compact) = match &parsed {
        Parsed::Open { path, dump, compact } => (path.clone(), *dump, *compact),
        Parsed::New { path, compact } => (path.clone(), false, *compact),
        Parsed::Help => unreachable!("handled above"),
    };
    let mut model = if route(&parsed) == Route::Create {
        // Step 2: an absent path under `new` starts a create
        // session — edit mode on an empty buffer, nothing
        // written to disk until a save exists (Stage 2).
        Model::create_session(path, loaded_theme, compact)
    } else {
        let profiles = rrg::tier2::LazyProfiles::new(None);
        let loaded = match outline::process_file(&path, &profiles) {
            Ok(loaded) => loaded,
            Err(LoadError::Skipped(notice)) => {
                eprintln!("{notice}");
                return ExitCode::from(1);
            }
            Err(LoadError::Failed(reason)) => {
                eprintln!("ERROR {path} {reason}");
                return ExitCode::from(1);
            }
        };
        let model = Model::with_options(loaded, loaded_theme, compact);
        if dump {
            let mut out = String::new();
            for row in &model.rows {
                out.push_str(&row.text);
                out.push('\n');
            }
            print!("{out}");
            return ExitCode::SUCCESS;
        }
        model
    };
    // Only interactive runs reach this point — `--help`
    // returned above and `--dump` returned inside the
    // construction — so only they restore the last run's
    // theme preset and compact choice from the state file
    // and persist changes to them as they happen (see
    // `gev::state`). Dump output stays purely a function
    // of its flags: it neither reads nor writes state.
    // The AI config template joins the theme file as a
    // startup creation: interactive runs only (this
    // point is past both early returns), best-effort,
    // never overwriting an existing ai.toml. The config
    // itself is only read when the `a` key is pressed.
    let _ = gev::ai::ensure_template();
    let stored = state::load();
    model.attach_state(state::path(), stored, compact);
    match app::run(model) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gev-editor: {e}");
            ExitCode::from(1)
        }
    }
}

/// On panic, restore the terminal (raw mode off, mouse capture
/// off, cursor visible) before the default hook prints the panic
/// message, so the user is never left with a wedged terminal.
fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = io::stdout();
        let _ = out.execute(crossterm::event::DisableMouseCapture);
        let _ = out.execute(crossterm::cursor::Show);
        let _ = crossterm::terminal::disable_raw_mode();
        original(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bare_path_opens_as_before() {
        assert_eq!(
            parse_args(&args(&["file.rs"])),
            Ok(Parsed::Open {
                path: "file.rs".to_string(),
                dump: false,
                compact: false
            })
        );
        assert_eq!(
            parse_args(&args(&["--dump", "--compact", "file.rs"])),
            Ok(Parsed::Open {
                path: "file.rs".to_string(),
                dump: true,
                compact: true
            })
        );
        // Flags after the path keep working, as before.
        assert_eq!(
            parse_args(&args(&["file.rs", "--compact"])),
            Ok(Parsed::Open {
                path: "file.rs".to_string(),
                dump: false,
                compact: true
            })
        );
    }

    #[test]
    fn retired_theme_flag_is_a_usage_error() {
        // `--theme` was removed (the presets announce
        // themselves on `t` and persist; the template
        // documents itself): like any unrecognised `--`
        // flag it is now a usage error, alone or combined.
        assert_eq!(parse_args(&args(&["--theme"])), Err(()));
        assert_eq!(parse_args(&args(&["--theme", "a.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["--bogus"])), Err(()));
        assert_eq!(parse_args(&args(&["a.rs", "--bogus"])), Err(()));
        assert_eq!(parse_args(&args(&["--bogus", "a.rs"])), Err(()));
    }

    #[test]
    fn help_alone_is_the_help_route() {
        assert_eq!(parse_args(&args(&["--help"])), Ok(Parsed::Help));
        assert_eq!(parse_args(&args(&["-h"])), Ok(Parsed::Help));
        // Only alone: combined with anything else, the
        // token is an extra token and the invocation is a
        // usage error, exactly like a second path.
        assert_eq!(parse_args(&args(&["--help", "a.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["a.rs", "--help"])), Err(()));
        assert_eq!(parse_args(&args(&["-h", "a.rs"])), Err(()));
    }

    #[test]
    fn new_takes_exactly_one_path() {
        assert_eq!(
            parse_args(&args(&["new", "draft.rs"])),
            Ok(Parsed::New {
                path: "draft.rs".to_string(),
                compact: false
            })
        );
        // --compact keeps its meaning alongside `new`, in
        // either position.
        for v in [&["new", "--compact", "d.rs"][..], &["--compact", "new", "d.rs"][..]] {
            assert_eq!(
                parse_args(&args(v)),
                Ok(Parsed::New {
                    path: "d.rs".to_string(),
                    compact: true
                })
            );
        }
        // No path, two paths, and a doubled verb are usage
        // errors.
        assert_eq!(parse_args(&args(&["new"])), Err(()));
        assert_eq!(parse_args(&args(&["new", "a.rs", "b.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["new", "new", "a.rs"])), Err(()));
    }

    #[test]
    fn new_with_dump_is_a_usage_error() {
        // `--dump` makes no sense for a file that does not
        // exist yet: error cleanly (exit 2 via the caller)
        // rather than panicking or guessing. (The retired
        // `--theme` combination errors too, now via the
        // unrecognised-flag rule pinned above.)
        assert_eq!(parse_args(&args(&["new", "--dump", "a.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["--dump", "new", "a.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["new", "--theme", "a.rs"])), Err(()));
    }

    #[test]
    fn usage_errors_from_the_old_grammar_still_error() {
        assert_eq!(parse_args(&args(&[])), Err(()));
        assert_eq!(parse_args(&args(&["a.rs", "b.rs"])), Err(()));
        assert_eq!(parse_args(&args(&["--dump"])), Err(()));
    }

    #[test]
    fn route_new_on_absent_path_creates_on_existing_path_opens() {
        let dir = std::env::temp_dir().join(format!(
            "gev-step2-route-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let existing = dir.join("here.rs");
        std::fs::write(&existing, "fn a() {}\n").expect("temp file writes");
        let absent = dir.join("not-here.rs");
        let existing_s = existing.to_string_lossy().into_owned();
        let absent_s = absent.to_string_lossy().into_owned();

        let new_absent = Parsed::New {
            path: absent_s.clone(),
            compact: false,
        };
        assert_eq!(route(&new_absent), Route::Create);
        let new_existing = Parsed::New {
            path: existing_s.clone(),
            compact: false,
        };
        assert_eq!(
            route(&new_existing),
            Route::Open,
            "`new` on an existing path is a normal open"
        );
        // A bare path is never a create route, even when
        // absent (it errors in the loader, as before).
        let bare_absent = Parsed::Open {
            path: absent_s,
            dump: false,
            compact: false,
        };
        assert_eq!(route(&bare_absent), Route::Open);
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }
}
