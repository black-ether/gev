//! `rrg` — fast, language-agnostic code outline CLI (binary entry point).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = rrg::cli::parse();
    rrg::cli::run(args)
}
