//! `rrg` — fast, language-agnostic code outline CLI.
//!
//! Prints a folded, numbered outline of source files: structure, comments,
//! line ranges. A second command (`rrg get`) fetches a section by number.
//! Consumer is a small language model (0.3B–2B) that cannot read whole files.
//!
//! P1 status: data model, generic (tier 3) fallback, language detection,
//! full outline + `get` CLI, and core tests are implemented. Tree-sitter
//! mapping (P2) and TOML profiles (P3) are still to come; `--tier
//! treesitter|profile` fall back to generic with a notice.

mod cli;
mod detect;
mod model;
mod output;
mod rules;
mod tier1;
mod tier2;
mod tier3;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = cli::parse();
    cli::run(args)
}
