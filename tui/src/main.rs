//! `rrg-view` — inline, clickable outline viewer for `rrg`
//! (TUI Step 0 prototype; see `docs/tui/STEP-0-PLAN.md`).
//!
//! Usage:
//!   rrg-view <file>         open the file's outline in the viewer
//!   rrg-view --dump <file>  print the collapsed view's rows as
//!                           plain text and exit (the first frame,
//!                           for parity checks against `rrg`)
//!   rrg-view --compact <file>
//!                           open (or dump, with `--dump`) in
//!                           compact mode: the root line rows
//!                           (lines belonging to no top-level
//!                           section) are omitted; the `c` key
//!                           toggles the mode live in the viewer
//!   rrg-view --theme        print the effective highlight
//!                           theme (and where it came from) and
//!                           exit; see `docs/tui/THEME.md`

use std::io;
use std::process::ExitCode;

use crossterm::ExecutableCommand as _;

use rrg_view::app::{self, Model};
use rrg_view::outline::{self, LoadError};
use rrg_view::theme;

fn main() -> ExitCode {
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--theme" {
        // Print the effective theme and exit, without
        // opening a file.
        let loaded = theme::load();
        print!("{}", theme::format_listing(&loaded));
        return ExitCode::SUCCESS;
    }
    let mut dump = false;
    let mut compact = false;
    let mut path: Option<String> = None;
    for arg in &args {
        match arg.as_str() {
            "--dump" => dump = true,
            "--compact" => compact = true,
            _ if path.is_none() => path = Some(arg.clone()),
            _ => {
                eprintln!("usage: rrg-view [--dump] [--compact] <file>\n       rrg-view --theme");
                return ExitCode::from(2);
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: rrg-view [--dump] [--compact] <file>\n       rrg-view --theme");
        return ExitCode::from(2);
    };
    // The theme is loaded once, here at startup, and
    // threaded into the viewer; `--dump` ignores it (its
    // output is plain text, byte-identical either way).
    let loaded_theme = theme::load();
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
    match app::run(model) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rrg-view: {e}");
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
