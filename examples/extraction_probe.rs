//! Development/validation probe for the independent extraction
//! modules. This is **not** an rrg command and does not propose a
//! final CLI. It exists so regression scripts can compare structured
//! Rust output with the preserved Python prototypes on identical
//! inputs and measure extraction time without going through rrg's
//! renderer.
//!
//! Usage: `extraction_probe markdown <file>`

use std::env;
use std::fs;
use std::process::ExitCode;

use rrg::extract::{extract_markdown, SourceInput};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: extraction_probe <markdown> <file>");
        return ExitCode::from(2);
    }
    let content = match fs::read_to_string(&args[2]) {
        Ok(content) => content,
        Err(err) => {
            eprintln!("{}: {err}", args[2]);
            return ExitCode::from(1);
        }
    };
    let input = SourceInput::new(&content);
    let json = match args[1].as_str() {
        "markdown" => serde_json::to_string_pretty(&extract_markdown(input)),
        _ => {
            eprintln!("unknown extraction kind: {}", args[1]);
            return ExitCode::from(2);
        }
    };
    match json {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("serialization failed: {err}");
            ExitCode::from(1)
        }
    }
}
