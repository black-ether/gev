//! `rrg` — fast, language-agnostic code outline CLI.
//!
//! Prints a folded, numbered outline of source files: structure, comments,
//! line ranges. A second command (`rrg get`) fetches a section by number.
//! Consumer is a small language model (0.3B–2B) that cannot read whole files.
//!
//! P0 status: skeleton only. CLI parsing exists; outline/get execution is
//! stubbed (exit code 2, "not yet implemented") until P1 fills in the tiers.
//! The one working piece is the tree-sitter proof in [`tier1`].

mod cli;
mod detect;
mod model;
mod output;
mod tier1;
mod tier2;
mod tier3;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = cli::parse();
    match cli::run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("rrg: {e}");
            ExitCode::from(2)
        }
    }
}
