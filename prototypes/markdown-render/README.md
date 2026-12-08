# Markdown rendering prototype (scratch)

Question: what does it cost, in binary size, to render gev's AI answers
as styled terminal markdown instead of raw text?

Two routes were prototyped on 2026-12-08 (Linux x86-64, rustc 1.100.0,
release `opt-level = 2`, matching the repo profile). Sizes are for a
standalone stdin→stdout binary per variant; the baseline is the same
shell with no dependencies, so the delta is the rendering cost.

| Variant | Unstripped | Stripped | Delta (stripped) |
|---|---:|---:|---:|
| baseline (no deps) | 453,776 B | 343,728 B | — |
| pulldown-cmark 0.13.6 + own ANSI renderer | 1,277,560 B | 779,032 B | **+435,304 B** |
| mdcat renderer, trimmed | 27,073,504 B | 21,254,864 B | +20,911,136 B |

## Verdict

**mdcat is out** (Jo, 2026-12-08: too big). The trimmed build is
`pulldown-cmark-mdcat` 2.20.2 with default features off (no
svg/image-processing/sixel) and an empty syntect `SyntaxSet`, i.e. no
code highlighting — the same scope as the hand-rolled prototype. It is
still 21 MB stripped because Mermaid rendering, LaTeX math with
embedded fonts, emoji substitution, frontmatter parsing
(YAML/TOML/JSON) and syntect are non-optional dependencies. Its
`Cargo.lock` held 437 packages against pulldown's 5. The
default-features build was not finished once the trimmed number landed;
it can only be larger. The mdcat prototype code was deleted; this note
is the record.

**pulldown-cmark + own renderer is the route.** ~0.44 MB over the
floor (including `terminal_size` for width detection; gev already
carries crossterm, so production may not need it), full control
of the skin, and plain text passes through
unchanged (`Yes, use the second one.` and `ls | grep foo` render
verbatim — the parser finds no structure, so nothing is decorated).

## What's here

- `INTEGRATION.md` — the note for Ether: exact hook point in
  gev-cli, the gate rules, acceptance checks.
- `pulldown/` — the renderer plus the gate (`src/render.rs`, the
  module Ether would lift into gev-cli; `src/main.rs` is a thin
  stdin shell with `--raw` / `--render` to exercise the gate). Headings, paragraphs wrapped to the
  terminal's actual width (capped at 100; `MD_PULLDOWN_WIDTH` /
  `COLUMNS` override), tables fitted to that width with wrapped
  cells, long code lines and URLs hard-wrapped — agent output is
  routinely wider than the window, and nothing may overflow it. ordered/unordered/task lists (nested), boxed tables, code
  fences (background + language label, no syntax highlighting), quote
  bar, horizontal rule, inline bold/italic/strikethrough/code, OSC 8
  links, footnote references.
- `baseline/` — no-dependency shell for the size floor.
- `sample.md` — one representative LLM answer; both variants render it.
- `measure.sh` — rebuild and re-measure.

Run it: `cargo build --release` in `pulldown/`, then
`../../target/release/md-pulldown < ../sample.md` (the repo's
`.cargo/config.toml` puts binaries in the shared repo-root `target/`).

## The gate (done, in render.rs)

`render_answer(answer, &gate)` decides once, on the whole answer —
gev buffers the committed Final answer before printing, so there
is no streaming timing problem. `--raw` wins; Auto + non-TTY /
`NO_COLOR` / `TERM=dumb` stays byte-identical raw; a lone short
fence returns its body for copying; bare JSON and structure-free
answers stay verbatim; everything else renders fitted to width.
Seven unit tests pin the rules. `StreamRenderer` in the same
module is the streaming variant for a future streaming-output
setting: deltas in, rendered completed blocks out (tables/fences
whole, lone first fence held); 6 more tests, char-by-char
feeding included. See INTEGRATION.md for the disposition caveat
that makes stdout streaming a contract decision, not a renderer
problem.

## Not yet done (production decisions, not prototype gaps)
- Syntax highlighting inside code blocks (Full tier; syntect is already
  in gev-editor). Lite keeps the plain background.
- Light/dark skin; CJK-aware visible-width counting (the
  prototype counts chars, so wide glyphs can still overflow).
