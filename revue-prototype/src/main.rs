//! Scratch prototype: revue as a possible gev front end.
//!
//! Deliberately thin. The UI owns no AI logic: Enter spawns
//! `gev "<question>"` (path from $GEV_BIN, default `gev`), a reader
//! thread forwards stdout chunks over a channel, and `Event::Tick`
//! drains the channel into the markdown transcript. `--demo` fakes a
//! streaming answer so the UI can be judged without a model.
//!
//! A real front end would host gev-ai's `Session` and poll it on
//! Tick instead of shelling out; the subprocess route is used here
//! because it needs no production-crate changes, and because the
//! chunk timing it exposes is itself evidence (gev prints the final
//! answer to stdout, so chunks may arrive whole).

use revue::prelude::*;
use revue::widget::Slider; // not in the prelude in 3.19.0
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

enum Msg {
    Chunk(String),
    Stderr(String),
}

struct Front {
    transcript: String,
    input: Input,
    status: String,
    rx: Option<Receiver<Msg>>,
    child: Option<Child>,
    started: Option<Instant>,
    chunks: usize,
    bytes: usize,
    demo: bool,
    demo_tokens: Vec<&'static str>,
    demo_next: usize,
    ticks: u64,
}

impl Front {
    fn new(demo: bool) -> Self {
        Self {
            transcript: String::from(
                "# gev\n\nAsk below. Enter sends the question to `gev`; \
                 the answer renders here as markdown.\n",
            ),
            input: Input::new().placeholder("Ask gev...  (q quits when empty)"),
            status: if demo {
                "demo mode: Enter streams a fake answer".into()
            } else {
                "ready".into()
            },
            rx: None,
            child: None,
            started: None,
            chunks: 0,
            bytes: 0,
            demo,
            demo_tokens: Vec::new(),
            demo_next: 0,
            ticks: 0,
        }
    }

    fn busy(&self) -> bool {
        self.rx.is_some() || self.demo_next < self.demo_tokens.len()
    }

    fn ask(&mut self) {
        let question = self.input.text().trim().to_string();
        if question.is_empty() || self.busy() {
            return;
        }
        self.input.clear();
        self.transcript
            .push_str(&format!("\n\n---\n\n**You:** {question}\n\n"));
        self.chunks = 0;
        self.bytes = 0;
        self.started = Some(Instant::now());

        if self.demo {
            self.demo_tokens = vec![
                "## Answer\n\n",
                "This is a **fake streaming** answer, ",
                "appended a few tokens per tick, ",
                "to judge whether the markdown pane ",
                "follows the tail and reflows cleanly.\n\n",
                "- first point\n",
                "- second point with `inline code`\n",
                "- third point, a longer one that should wrap at the pane width without breaking the layout\n\n",
                "```rust\nfn main() {\n    println!(\"hello from gev\");\n}\n```\n\n",
                "> A block quote to check styling.\n",
            ];
            self.demo_next = 0;
            self.status = "streaming (demo)...".into();
            return;
        }

        let gev = std::env::var("GEV_BIN").unwrap_or_else(|_| "gev".into());
        let spawned = Command::new(&gev)
            .arg(&question)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
                let (tx, rx) = channel::<Msg>();
                if let Some(mut out) = child.stdout.take() {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        loop {
                            match out.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    let s = String::from_utf8_lossy(&buf[..n]).into_owned();
                                    if tx.send(Msg::Chunk(s)).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
                if let Some(mut err) = child.stderr.take() {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let mut s = String::new();
                        let _ = err.read_to_string(&mut s);
                        if !s.trim().is_empty() {
                            let _ = tx.send(Msg::Stderr(s));
                        }
                    });
                }
                self.rx = Some(rx);
                self.child = Some(child);
                self.status = format!("asking {gev} ...");
            }
            Err(e) => {
                self.transcript
                    .push_str(&format!("> could not spawn `{gev}`: {e}\n"));
                self.status = "spawn failed (set GEV_BIN)".into();
            }
        }
    }

    /// Drain subprocess messages / advance the demo stream.
    /// Returns true when the UI needs a redraw.
    fn on_tick(&mut self) -> bool {
        self.ticks += 1;
        let mut dirty = false;

        if self.demo_next < self.demo_tokens.len() && self.ticks % 4 == 0 {
            let tok = self.demo_tokens[self.demo_next];
            self.demo_next += 1;
            self.chunks += 1;
            self.bytes += tok.len();
            self.transcript.push_str(tok);
            dirty = true;
            if self.demo_next == self.demo_tokens.len() {
                self.finish("demo done");
            }
        }

        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(Msg::Chunk(s)) => {
                        self.chunks += 1;
                        self.bytes += s.len();
                        self.transcript.push_str(&s);
                        dirty = true;
                    }
                    Ok(Msg::Stderr(s)) => {
                        // gev progress/errors go to stderr; keep them
                        // visible in the transcript, not just status.
                        for line in s.lines() {
                            let line = line.trim();
                            if !line.is_empty() {
                                self.transcript.push_str(&format!("> {line}\n"));
                            }
                        }
                        dirty = true;
                    }
                    Err(_) => break,
                }
            }
        }

        if self.rx.is_some() {
            if let Some(child) = &mut self.child {
                if let Ok(Some(status)) = child.try_wait() {
                    // Give the reader threads a beat to flush, then close.
                    self.child = None;
                    self.rx = None;
                    self.finish(&format!("gev exited {}", status.code().unwrap_or(-1)));
                    dirty = true;
                }
            }
        }
        dirty
    }

    fn finish(&mut self, what: &str) {
        let secs = self
            .started
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        self.status = format!(
            "{what}: {} chunk(s), {} bytes, {:.2}s",
            self.chunks, self.bytes, secs
        );
        self.started = None;
    }
}

impl View for Front {
    fn render(&self, ctx: &mut RenderContext) {
        let layout = vstack()
            .gap(1)
            .child_sized(
                Text::new("gev — revue front-end prototype").bold().fg(Color::CYAN),
                1,
            )
            .child_flex(
                Border::rounded()
                    .title("Transcript")
                    .child(markdown(&self.transcript)),
                1.0,
            )
            .child_sized(Border::rounded().child(self.input.clone()), 3)
            .child_sized(
                Text::new(format!(
                    "{}   |   Enter: ask   q/Ctrl+C: quit",
                    self.status
                ))
                .fg(Color::rgb(128, 128, 128)),
                1,
            );
        layout.render(ctx);
    }
}


// ---------------------------------------------------------------------
// --showcase: charts + interactive elements + the image gap.
// Answers "can it do HTML-like UI?" concretely: bar chart, sparkline
// and gauge render from live state; slider/checkbox/buttons are real
// widgets but event routing is manual (the app matches keys/mouse and
// mutates state — there is no DOM-style onClick bubbling); the Image
// widget exists behind the `image` feature but paints placeholder
// cells only in 3.19.0 (Kitty escape built, never emitted), so this
// panel shows that placeholder behaviour as text instead of enabling
// a feature that cannot display a picture yet.
// ---------------------------------------------------------------------

struct Showcase {
    value: f64,       // 0..=100, driven by Left/Right and mouse wheel
    animate: bool,    // Space toggles chart animation
    ticks: u64,
    history: Vec<f64>,
}

impl Showcase {
    fn new() -> Self {
        Self { value: 65.0, animate: true, ticks: 0, history: vec![40.0, 55.0, 48.0, 62.0] }
    }
}

impl View for Showcase {
    fn render(&self, ctx: &mut RenderContext) {
        let t = self.ticks as f64 * 0.08;
        let wave = if self.animate { t.sin() * 20.0 } else { 0.0 };
        let chart = BarChart::new()
            .bar("ask", (120.0 + wave).round())
            .bar("pipe", (180.0 - wave * 0.5).round())
            .bar("edit", (150.0 + wave * 0.3).round())
            .bar("shell", self.value * 2.0)
            .show_values(true)
            .fg(Color::GREEN);
        let left = Border::rounded().title("Charts (live)").child(
            vstack()
                .gap(1)
                .child_flex(chart, 1.0)
                .child_sized(Sparkline::new(self.history.clone()).fg(Color::CYAN), 1)
                .child_sized(Gauge::new().value(self.value / 100.0).label("load"), 1),
        );
        let right = Border::rounded().title("Interactive").child(
            vstack()
                .gap(1)
                .child_sized(
                    Slider::new().value(self.value).range(0.0, 100.0)
                        .label("shell").show_value(true).focused(true),
                    1,
                )
                .child_sized(Checkbox::new("animate charts (Space)").checked(self.animate), 1)
                .child_sized(
                    hstack().gap(2)
                        .child_sized(Button::primary("Ask"), 7)
                        .child_sized(Button::new("Cancel"), 10),
                    1,
                )
                .child_sized(Text::new("Left/Right or mouse wheel: slider"), 1)
                .child_flex(
                    Border::rounded().title("Image").child(Text::new(
                        "Image widget: placeholder only in 3.19.0\n(no Kitty/Sixel output yet)",
                    )),
                    1.0,
                ),
        );
        vstack()
            .gap(1)
            .child_sized(Text::new("gev — revue showcase: charts / interactive / image").bold().fg(Color::CYAN), 1)
            .child_flex(hstack().gap(1).child_flex(left, 1.0).child_flex(right, 1.0), 1.0)
            .child_sized(Text::new("q: quit"), 1)
            .render(ctx);
    }
}

fn run_showcase() -> Result<()> {
    let mut app = App::builder().build();
    app.run(Showcase::new(), |event, state, app| match event {
        Event::Tick => {
            state.ticks += 1;
            if state.animate && state.ticks % 6 == 0 {
                state.history.push(state.value);
                if state.history.len() > 40 { state.history.remove(0); }
                true
            } else { state.animate }
        }
        Event::Key(key) if key.key == Key::Char('q') => { app.quit(); false }
        Event::Key(key) if key.key == Key::Left => {
            state.value = (state.value - 5.0).max(0.0); true
        }
        Event::Key(key) if key.key == Key::Right => {
            state.value = (state.value + 5.0).min(100.0); true
        }
        Event::Key(key) if key.key == Key::Char(' ') => {
            state.animate = !state.animate; true
        }
        Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollUp => {
            state.value = (state.value + 5.0).min(100.0); true
        }
        Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollDown => {
            state.value = (state.value - 5.0).max(0.0); true
        }
        _ => false,
    })
}

fn main() -> Result<()> {
    if std::env::args().any(|a| a == "--showcase") {
        return run_showcase();
    }
    let demo = std::env::args().any(|a| a == "--demo");
    let mut app = App::builder().build();
    app.run(Front::new(demo), |event, state, app| match event {
        Event::Tick => state.on_tick(),
        Event::Key(key) if key.key == Key::Char('c') && key.ctrl => {
            app.quit();
            false
        }
        Event::Key(key) if key.key == Key::Char('q') && state.input.text().is_empty() => {
            app.quit();
            false
        }
        Event::Key(key) if key.key == Key::Enter => {
            state.ask();
            true
        }
        Event::Key(key) => state.input.handle_key(&key.key),
        _ => false,
    })
}
