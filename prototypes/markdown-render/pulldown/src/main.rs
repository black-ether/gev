//! Thin stdin→stdout shell over `render`, so the gate can be
//! exercised exactly as gev would use it:
//!   gev "question" | md-pulldown            (auto: renders, stdout is a TTY)
//!   gev "question" | md-pulldown > out      (auto: raw, stdout is a file)
//!   cat answer.md | md-pulldown --render    (force)
//!   cat answer.md | md-pulldown --raw       (never)
//!   slow-producer | md-pulldown --stream    (block-by-block as chunks arrive)

mod render;

use std::io::{self, Read, Write};

use render::{Gate, RenderMode, StreamRenderer};

fn main() {
    let mut mode = RenderMode::Auto;
    let mut stream = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--raw" => mode = RenderMode::Never,
            "--render" => mode = RenderMode::Always,
            "--stream" => stream = true,
            other => {
                eprintln!(
                    "md-pulldown: unknown argument {other} (use --raw, --render, --stream)"
                );
                std::process::exit(2);
            }
        }
    }
    let gate = Gate::from_env(mode);
    if stream {
        // Feed the stream renderer in small chunks, flushing each
        // completed block as it renders. Incomplete UTF-8 at a
        // chunk boundary is held for the next chunk.
        let mut sr = StreamRenderer::new(gate);
        let stdout = io::stdout();
        let mut out = stdout.lock();
        let mut pending: Vec<u8> = Vec::new();
        let mut buf = [0u8; 64];
        loop {
            let n = io::stdin().lock().read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            pending.extend_from_slice(&buf[..n]);
            let valid = match std::str::from_utf8(&pending) {
                Ok(_) => pending.len(),
                Err(e) => e.valid_up_to(),
            };
            if valid > 0 {
                let text = String::from_utf8_lossy(&pending[..valid]).into_owned();
                pending.drain(..valid);
                let rendered = sr.push(&text);
                let _ = out.write_all(rendered.as_bytes());
                let _ = out.flush();
            }
        }
        if !pending.is_empty() {
            let text = String::from_utf8_lossy(&pending).into_owned();
            let _ = out.write_all(sr.push(&text).as_bytes());
        }
        let _ = out.write_all(sr.finish().as_bytes());
        let _ = out.flush();
        return;
    }
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let out = render::render_answer(&input, &gate);
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
}
