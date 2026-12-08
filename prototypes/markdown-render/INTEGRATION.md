# For Ether — integrating markdown rendering into gev

Branch: `scratch/markdown-render-prototype` (based on
`windows-w5-verify` @ `cea8dad`; rebase onto current tip freely —
nothing here touches production files). Jo tested the prototype on
Windows: good on files, and after the width fix, fitted to the
terminal on wide agent output. mdcat was measured and rejected
(21 MB trimmed); this is pulldown-cmark + a hand-rolled renderer,
~+0.43 MB stripped on the gev binary (measure again after wiring).

## The one fact that makes this easy

gev already buffers the whole committed Final answer and prints it
from a single site (`ask_with_prompt`, the `Ok(answer)` arm). So
there is no streaming problem and no per-block timing: the gate
sees the complete answer and decides once. Rendering is a pure
`String -> String` transform at that one print site. The record /
log keeps the raw answer; only the stdout view changes.

## What to copy

1. `prototypes/markdown-render/pulldown/src/render.rs` →
   `cli/src/render.rs`, add `mod render;` to `cli/src/main.rs`.
   The only entry point is `render::render_answer(&answer, &gate)`.
   It carries its own unit tests (gate rules below).
2. In `cli/Cargo.toml`:
   `pulldown-cmark = { version = "=0.13.6", default-features = false }`
   with a comment in the house style. This changes the manifest
   boundary the CI closure check enforces — update that check and
   the "entire dependency surface" comment deliberately; that is a
   decision to record, not a detail to slip past.
3. Delete `detect_width`'s `terminal_size` dependency from the
   copied module: gev-cli already carries crossterm, so width is
   `crossterm::terminal::size()` capped at 100. (The prototype
   needed `terminal_size` only because it stands alone.)

## The gate (already implemented + tested in render.rs)

`render_answer` decides, in order:

1. `--raw` (`RenderMode::Never`) → verbatim.
2. Auto + stdout not a TTY, or `NO_COLOR`, or `TERM=dumb` →
   verbatim. **Scripts and pipes see byte-identical output to
   today**; only a human at a terminal sees rendering.
3. A lone short fenced block (≤3 lines) → its body verbatim, so a
   command answer copies cleanly.
4. Bare JSON → verbatim.
5. No markdown structure found by the parser (plain paragraph,
   bare command, path, number) → verbatim. Parser events, not
   regexes: `ls | grep x` is not a table.
6. Otherwise render, fitted to terminal width: paragraphs wrap,
   tables shrink widest columns and wrap cells, long code lines
   and URLs hard-wrap. Nothing overflows the window.

Wiring: add `raw: bool` to `AskArgs`/`AskSpec`, parse `--raw` in
`parse_ask_args` beside `--log`, one HELP line
(`gev --raw "question"   ask, print the answer unrendered`), then
at the print site:

```rust
let gate = render::Gate {
    mode: if spec.raw { render::RenderMode::Never } else { render::RenderMode::Auto },
    stdout_is_tty: std::io::stdout().is_terminal(),
    no_color: std::env::var_os("NO_COLOR").is_some(),
    term_dumb: std::env::var("TERM").is_ok_and(|t| t == "dumb"),
    width: crossterm::terminal::size()
        .map(|(w, _)| (w as usize).min(100))
        .unwrap_or(88),
};
let answer = render::render_answer(&answer, &gate);
```

(Or keep `Gate::from_env` and swap its width source — either way
the decision logic stays unit-testable as data.)

## Output contract amendment

The cli header says "stdout carries ONLY the committed Final
answer". That stays true in substance; the wording needs one
clause: on a terminal the answer is rendered markdown, piped or
`--raw` it is the raw markdown byte-for-byte. Existing tests that
capture stdout through a pipe should pass unchanged — that is the
regression check that the gate is honest.

## Acceptance checks

- `gev "question"` at a terminal: structured answer rendered,
  fitted to the window; short/plain answer unchanged.
- `gev "question" | cat`, `> file`, `--raw`: byte-identical to
  before this change.
- Wide table / long code line answer: nothing exceeds the window.
- Lone command answer: copies cleanly.
- gev binary size delta recorded (expect ≈ +0.43 MB stripped).
- Windows + macOS CI green, closure-boundary check updated.

## Out of scope / later

- Editor AI panel rendering (separate surface, ratatui; reuse the
  gate rules, not this ANSI module).
- Syntax highlighting inside code blocks (Full tier; syntect is
  already in gev-editor). Lite keeps the plain background.
- A config-file render setting — `--raw` only for v1 unless Jo
  asks. Width cap (100) and lone-fence threshold (3 lines) are
  Jo's to tune after living with it.
- CJK visible width: the prototype counts chars, so wide glyphs
  can still overflow; `unicode-width` is the fix if it bites.
