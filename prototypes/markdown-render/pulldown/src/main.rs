//! Thin stdin→stdout shell over `render::render_answer`, so the gate
//! can be exercised exactly as gev would use it:
//!   gev "question" | md-pulldown          (auto: renders, stdout is a TTY)
//!   gev "question" | md-pulldown > out    (auto: raw, stdout is a file)
//!   cat answer.md | md-pulldown --render  (force)
//!   cat answer.md | md-pulldown --raw     (never)

mod render;

use std::io::{self, Read};

use render::{Gate, RenderMode};

fn main() {
    let mut mode = RenderMode::Auto;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--raw" => mode = RenderMode::Never,
            "--render" => mode = RenderMode::Always,
            other => {
                eprintln!("md-pulldown: unknown argument {other} (use --raw or --render)");
                std::process::exit(2);
            }
        }
    }
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let out = render::render_answer(&input, &Gate::from_env(mode));
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
}
