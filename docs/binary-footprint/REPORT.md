# gev binary footprint & distribution architecture — investigation report

Date: 2026-12-06 (CST). Branch: `experiment/binary-footprint` @ `c36331a`
(from `origin/refactor/app-modularization`, Ether's app.rs modularization
tip). Worktree: `~/workspace/rrg-binary-footprint/`. No production
architecture was modified, no branch merged, nothing pushed.
Toolchain: cargo/rustc 1.100.0, Linux x86-64, 1.5 shared cores.

Product direction (Jo, 2026-12-06): gev is a fast, lightweight terminal
utility. In the future, `gev -a <prompt>` should answer ordinary
questions without requiring the viewer, editor, or bundled Tree-sitter
grammars.

**Headline:** the binary is dominated by one thing — the 23 bundled
Tree-sitter grammar parse tables, ~35.1 MiB of the 44.6 MiB `rrg`
binary (79%) and ~35.6 MiB of the 48.3 MiB `gev` binary. Everything
else combined (the rrg engine, the TUI, the AI/TLS stack, Syntect,
the standard library) is ~9–13 MiB. The minimal AI-only proof of
concept is **3.51 MiB unstripped / 2.70 MiB stripped** — a 13×
reduction from full gev — and it works end to end against a local
mock. The recommendation is a **thin `gev` launcher plus separate
helper executables, shipped as one install**, with the AI-only path
needing only the launcher.

All numbers below are MEASURED unless labelled ESTIMATE. Raw results,
commands, and scripts are in `runs/`.

---

## 1. Binary-size audit

### 1.1 Release binary sizes (MEASURED, clean release builds)

| binary | unstripped | MiB | stripped | MiB | strip saves |
|---|---|---|---|---|---|
| `rrg` | 44,583,168 | 42.52 | 43,024,688 | 41.03 | 1,558,480 (3.5%) |
| `gev` | 48,266,104 | 46.03 | 46,142,440 | 44.00 | 2,123,664 (4.4%) |
| `poc-ai-only` | 3,684,976 | 3.51 | 2,831,240 | 2.70 | 853,736 (23.2%) |

Build profiles: `rrg` uses `[profile.release] opt-level = 2, debug = false`
(root `Cargo.toml`). `tui/Cargo.toml` has **no** `[profile.release]`, so
`gev` builds with the default release profile (opt-level 3). Neither
crate enables LTO, `codegen-units = 1`, `strip`, or `panic = "abort"`
today. There is **no `[features]` section in either `Cargo.toml`** —
cargo feature-based builds would require adding feature flags first.

Build times (clean release builds, this machine): `rrg` 3m 04s,
`gev` 8m 05s, `poc-ai-only` 1m 16s.

### 1.2 Section breakdown (MEASURED, `size -A`)

**rrg** (total 43,025,520): `.rodata` 37,310,124 (86.7% of the file),
`.text` 4,194,150, `.rela.dyn` 568,608, `.data.rel.ro` 347,408,
`.eh_frame` 322,432, `.gcc_except_table` 140,580, `.data` 70,968.

**gev** (total 46,142,534): `.rodata` 38,138,108 (82.6%),
`.text` 5,960,726, `.rela.dyn` 679,896, `.eh_frame` 495,576,
`.data.rel.ro` 418,656, `.gcc_except_table` 257,264, `.data` 90,704.

**poc-ai-only** (total 2,828,191): `.text` 1,842,470,
`.rodata` 430,956, `.eh_frame` 216,304, `.rela.dyn` 119,352,
`.gcc_except_table` 87,760, `.data.rel.ro` 78,688.

The story is the same in both production binaries: **`.rodata`
dominates** (~83–87% of the file), and `.text` is small (4.0–5.7 MiB).
Stripping saves little on the production binaries (3.5–4.4%) because
`debug = false` is already set — there is almost no debug info to
remove. (It saves 23% on the PoC, whose `.text` is a larger share.)

### 1.3 Tree-sitter core and grammars (MEASURED)

`rrg` bundles the Tree-sitter core (`tree-sitter =0.27.2`) and **23**
grammar crates (bash, c, c-sharp, cpp, css, dart, elixir, erlang, go,
haskell, html, java, javascript, lua, php, python, r, ruby, rust,
scala, swift, typescript, zig).

Method: each grammar crate compiles its C parser to a `parser.o`
(`target/release/build/tree-sitter-*/out/*-parser.o`). The parse
tables live in `.rodata.ts_parse_table` / `.rodata.ts_small_parse_table`
/ `.rodata.ts_parse_actions` sections of those objects (verified by
`size -A` on the C# object: `.rodata.ts_parse_table` alone is
6,096,150 bytes). Summing one `parser.o` per grammar (the `size`
`dec` column):

| grammar | parser.o bytes | grammar | parser.o bytes |
|---|---|---|---|
| c-sharp | 7,212,467 | php | 1,049,739 |
| scala | 4,533,068 | zig | 691,351 |
| swift | 4,080,675 | c | 605,076 |
| haskell | 3,784,094 | erlang | 503,304 |
| cpp | 3,402,756 | r | 482,083 |
| ruby | 2,080,004 | python | 460,748 |
| dart | 1,456,793 | java | 413,393 |
| typescript | 1,409,778 | javascript | 409,812 |
| elixir | 1,392,005 | go | 216,448 |
| bash | 1,307,738 | css | 107,155 |
| rust | 1,111,596 | lua | 52,044 |
| | | html | 11,983 |

**Sum of the 23 `parser.o` files: 36,778,110 bytes (35.07 MiB).**
The final binary's `.rodata` is 37,310,124 bytes, so the grammars
account for ~98.6% of `.rodata` and **~82.5% of the whole `rrg`
binary**. The top 5 grammars (c-sharp, scala, swift, haskell, cpp)
alone are 23,113,058 bytes (22.04 MiB, 51.8% of `rrg`). C# alone is
7.2 MiB (16.2%).

`cargo-bloat --crates` confirms the shape from the other side: it
attributes only the `.text` section (4.0 MiB of the 44.6 MiB file) and
shows `[Unknown]` (the C lexers, `ts_lex`) as the largest `.text`
entry (1.3 MiB). The parse tables are data, not functions, so
function-level bloat tools systematically under-report them — the
`parser.o` measurement above is the correct attribution. The
Tree-sitter core itself is small: 36.2 KiB `.text`
(`cargo-bloat --crates`, rrg) and 70.9 KiB (gev).

`gev`'s `.rodata` (38,138,108) is 827,984 bytes larger than `rrg`'s
(37,310,124). That delta is the gev-only read-only data: the
Syntect syntax definitions, the tree-sitter highlight queries, and
the theme/config defaults — not the grammars (identical in both).

### 1.4 rrg structural engine (MEASURED)

The rrg library's own Rust code is small. `cargo-bloat --crates`
(`.text` only): `rrg` 724.3 KiB in the `rrg` binary (17.7% of
`.text`), 486.9 KiB in the `gev` binary. The largest single rrg
functions are `rrg::tier2::outline_profile` (30.6 KiB) and the
TOML profile deserializers (~27.6 KiB + 18.1 KiB). The engine's
cost is the grammars it drives, not its own code.

### 1.5 Ratatui and Crossterm (MEASURED, `.text` via cargo-bloat on gev)

`ratatui_core` 43.2 KiB + `ratatui_widgets` 23.6 KiB +
`crossterm` 28.3 KiB = **~95 KiB `.text`**. The TUI framework is
not a size driver. `gev`'s own code is 583.3 KiB `.text` (the
largest single crate in gev's `.text`).

### 1.6 Syntect and embedded syntax resources (MEASURED)

Small. `syntect` 64.4 KiB `.text` + `onig_sys` (oniguruma C) 31.3 KiB
`.text`. The vendored syntaxes in `tui/syntaxes/` are 5
`.sublime-syntax` files (HTML, Julia, Markdown, PowerShell,
Terraform) totalling **160,241 bytes** on disk. Syntect is not a
size driver; its removal would save well under 0.5 MiB.

### 1.7 AI client, HTTP and TLS (MEASURED)

Two independent measurements agree the AI stack is ~3 MiB total:

- **Repo-recorded Stage 0 measurement** (comment in
  `tui/Cargo.toml`): adding `ureq` + `rustls` + `serde_json` added
  **+2,990,800 bytes** to the release binary (44,895,400 →
  47,886,200, ~+2.9 MiB). The baseline is older (gev was 44.9 MB
  then), so this is the best measured total for the AI stack.
- **PoC `.text` breakdown** (`cargo-bloat --crates`, §2): the TLS
  stack is rustls 478.6 KiB + ring 243.4 KiB + webpki 62.1 KiB +
  `rustls_pki_types` 13.7 KiB ≈ 798 KiB `.text`; the HTTP layer is
  ureq 177.1 KiB + `ureq_proto` 64.4 KiB + `http` 37.6 KiB ≈ 279 KiB
  `.text`. The remaining ~1.9 MiB of the ~3 MiB total lives in
  `.rodata` / `.data.rel.ro` (notably webpki's trust anchors and
  ring's tables), which function-level bloat does not attribute.

The AI stack is the second-largest contributor after the grammars,
but it is an order of magnitude smaller (~3 MiB vs ~35 MiB).

### 1.8 Debug symbols and other sections (MEASURED)

`debug = false` is already set in the rrg release profile, and
`gev` builds with the default release profile (also `debug = false`
by default). The `strip` comparison (§1.1) shows only 1.56 MiB
(`rrg`) and 2.12 MiB (`gev`) of strippable content — mostly the
`.eh_frame` / `.symtab` leftovers, not debug info. There is no
large debug section to remove. `.eh_frame` + `.gcc_except_table`
together are 463 KiB (`rrg`) and 753 KiB (`gev`); `panic = "abort"`
would remove most of the unwinding tables, but that is an
ESTIMATE (not measured here) and changes panic behaviour.

### 1.9 Dependency breakdown summary (MEASURED, gev 48.27 MB)

| contributor | size (MB) | share of gev | how measured |
|---|---|---|---|
| Tree-sitter grammar parse tables (23) | ~35.1 | ~73% | sum of `parser.o` |
| AI client + HTTP + TLS (ureq/rustls/ring/webpki/serde_json) | ~2.99 | ~6% | repo Stage 0 measurement |
| Rust std library (`.text`) | ~0.51 | ~1% | cargo-bloat |
| rrg engine Rust code (`.text`) | ~0.49 | ~1% | cargo-bloat |
| gev own code (`.text`) | ~0.58 | ~1% | cargo-bloat |
| Ratatui + Crossterm (`.text`) | ~0.09 | <1% | cargo-bloat |
| Syntect + oniguruma (`.text`) + syntaxes | ~0.25 | <1% | cargo-bloat + `du` |
| Tree-sitter core (`.text`) | ~0.07 | <1% | cargo-bloat |
| regex stack (`.text`) | ~0.74 | ~2% | cargo-bloat |
| Other `.text` + sections + overhead | ~7.4 | ~15% | remainder (see note) |

Note: the "other" remainder is dominated by `.rodata` beyond the
grammar tables (~0.8 MiB), `.rela.dyn` + `.eh_frame` + `.data.rel.ro`
(~1.6 MiB), and the gap between the file size and the section totals
(headers, alignment, and the crates cargo-bloat attributes only
approximately. The `cargo-bloat` note applies: its per-crate numbers
are "a result of guesswork" and cover only `.text`. The grammar
(`parser.o`) and AI (Stage 0) figures are the firm ones; the rest
are `.text`-only attributions and should be read as lower bounds
for their crates' total contribution.

---

## 2. Minimal AI-only proof of concept

### 2.1 What it is

`poc-ai-only/` in the worktree (branch `experiment/binary-footprint`,
NOT added to any workspace, NOT a production component). A standalone
crate that reuses gev's OpenRouter transport shape from
`tui/src/ai.rs` by copying the minimal transport code — it does not
extract or redesign the production AI engine.

- **Config:** reads `ai.toml` with the same shape gev uses
  (`[[providers]]` list or the v1 flat fields, `provider` selector,
  per-field defaults), from `--config <path>`, else `$GEV_AI_CONFIG`,
  else `ai.toml` in the current directory, else the built-in defaults
  (OpenRouter `https://openrouter.ai/api/v1`, model
  `google/gemma-4-31b-it:free`, key env `OPENROUTER_API_KEY`).
- **Transport:** `ureq` 3.1.4 (`rustls` + `json` features) — the same
  pinned versions gev uses. Builds the identical request body
  (`model`, `messages`, `stream: true`, `usage: {include: true}`,
  `stream_options: {include_usage: true}`), POSTs to
  `{base_url}/chat/completions` with the same headers
  (`Content-Type`, `HTTP-Referer`, `X-Title: gev`, `Authorization:
  Bearer <key>`), streams the SSE `data:` lines, prints content
  deltas as they arrive, and prints a `usage: prompt=<n>
  completion=<n>` line to stderr when the provider reports usage.
- **Key handling:** read from the environment variable the config
  names, at send time, never stored or logged — the same rule as
  gev's `ai.rs`.
- **CLI:** `poc-ai-only [--config <ai.toml>] [--base-url <url>]
  [--model <slug>] <prompt...>` — one prompt, one streamed answer,
  then exit. No viewer, editor, outline, retrieval, agent loop, or
  conversation. `--base-url` exists so the transport can be verified
  against a local mock without a real key or network.

### 2.2 Measured footprint (MEASURED)

| | unstripped | stripped |
|---|---|---|
| `poc-ai-only` | 3,684,976 bytes (3.51 MiB) | 2,831,240 bytes (2.70 MiB) |

Sections: `.text` 1,842,470, `.rodata` 430,956, `.eh_frame`
216,304. `cargo-bloat --crates` (`.text` 1.8 MiB): rustls 478.6 KiB,
std 403.5 KiB, ring 243.4 KiB, ureq 177.1 KiB, toml 66.7 KiB,
`ureq_proto` 64.4 KiB, webpki 62.1 KiB, `toml_parser` 43.2 KiB,
`http` 37.6 KiB, serde_json 27.6 KiB, `poc_ai_only` (own code)
20.1 KiB, and 22 more crates 47.3 KiB. **The PoC's own code is
20.1 KiB `.text`** — the binary is the TLS stack, the HTTP client,
and the Rust standard library.

Dependency check (MEASURED, `cargo tree`): the PoC links **none** of
`rrg`, `tree-sitter`, `syntect`, `ratatui`, or `crossterm`. No
grammar, viewer, or editor code is present.

**Comparison:** full `gev` 48,266,104 bytes vs PoC 3,684,976 bytes —
the PoC is **13.1× smaller unstripped** (48.27 / 3.51) and **16.3×
smaller stripped** (46.14 / 2.70). The AI-only path needs ~3.5 MiB,
not ~48 MiB.

### 2.3 Verification (MEASURED, no real key or network)

No `OPENROUTER_API_KEY` is set in this environment, and no real key
was used. The transport was verified against a local mock
(`runs/mock_openrouter.py`, a tiny Python server mimicking the
OpenRouter chat-completions SSE endpoint):

- `./target/release/poc-ai-only --base-url http://127.0.0.1:8765
  --model test-model "What is the answer?"` printed `The answer is
  42.` (the streamed deltas), exited 0, and printed
  `usage: prompt=18 completion=5` to stderr (matching the mock's
  usage object).
- The request the mock received was byte-identical in shape to
  gev's: `{"messages":[{"content":"What is the answer?","role":"user"}],
  "model":"test-model","stream":true,"stream_options":{"include_usage":true},
  "usage":{"include":true}}`.
- Without a key and without `--base-url`, it exits 1 with a clear
  error (`no API key — set OPENROUTER_API_KEY (or pass --base-url
  for a local mock)`).
- Startup (`--help`, median of 5 runs): **1.51 ms** wall, 12.44 MiB
  peak RSS — vs `gev --help` 13.63 ms and `rrg --version` 1.97 ms.

The PoC was **not** verified against the live OpenRouter API
(no key in this environment). That is a limitation, not a failure:
the transport is the same code shape as gev's, and the mock
exercises the request building, SSE parsing, delta printing, and
usage reporting.

### 2.4 What the PoC establishes — and does not

- Establishes: the achievable footprint of an AI-only gev is
  ~3.5 MiB (unstripped) / ~2.7 MiB (stripped), using the existing
  transport and config, with no viewer/editor/grammars. The TLS
  stack is the floor (~0.8 MiB `.text` for rustls+ring+webpki);
  the PoC's own code is negligible (20 KiB `.text`).
- Does not establish: live-API behaviour, the cost of adding
  retrieval (the NEED: fetch path would reintroduce the rrg
  engine and some grammars), or the cost of a conversation
  (history is small — it is text, not code).

---

## 3. Distribution alternatives

Comparison basis (MEASURED where stated, ESTIMATE labelled). Startup
is local only (no network): `gev --help` 13.63 ms, `gev --dump`
on pp.ps1 275.63 ms, `rrg` on pp.ps1 34.71 ms, `poc-ai-only --help`
1.51 ms (all medians of 5 runs; method in `runs/measure_startup.py`).
Peak RSS is ~12.1–12.6 MiB for all of them on these small runs —
the binary's mapped pages dominate and do not differentiate the
options at this scale, so RSS is not a useful discriminator here;
the discriminator is wall time and size. Network inference latency
is excluded from every startup number (it is the API round-trip,
not local startup).

| | (a) Monolithic gev (as-is) | (b) Thin launcher + helpers | (c) Cargo feature builds | (d) Dynamic grammar libs | (e) Release opts (strip+LTO) |
|---|---|---|---|---|---|
| **Executable size** (MEASURED where noted) | 48.27 MB unstripped / 46.14 MB stripped | launcher ~3.5 MB (MEASURED PoC) + `rrg` 44.58 MB + viewer helper ~48 MB (the helpers are the current binaries) | `ai-only` ~3.5 MB (MEASURED PoC); `full` 48.27 MB (MEASURED) | main binary ~13 MB (ESTIMATE: 48.27 − ~35.1 grammar tables); grammars as ~35 MB of `.so` files | strip: −2.12 MB on gev (MEASURED); LTO+codegen-units=1 on rrg: −1.77 MB unstripped, −2.40 MB vs baseline unstripped when also stripped (MEASURED, §3.5) |
| **Total installed size** | 48.27 MB (gev) + 44.58 MB (rrg, if both ship) = ~92.9 MB | launcher 3.5 + rrg 44.58 + viewer ~48 = ~96 MB (ESTIMATE: slightly larger than (a), because the launcher duplicates a little transport code) | one binary per feature set; `ai-only` 3.5 MB, `full` 48.27 MB (MEASURED) | ~48 MB total (ESTIMATE: same bytes, split differently — main ~13 MB + ~35 MB of `.so`s) | same as (a) minus ~2–4 MB (MEASURED strip+LTO on rrg) |
| **Startup latency** (local, MEASURED) | `gev --help` 13.63 ms; `gev --dump` pp.ps1 275.63 ms | `gev -a` path: ~1.5 ms (MEASURED PoC `--help`); viewer path: same as (a) plus a process spawn (~1–2 ms, ESTIMATE) | `ai-only`: ~1.5 ms (MEASURED PoC); `full`: same as (a) (MEASURED) | main binary starts faster (ESTIMATE: fewer pages to map, but the win is small — the grammars are demand-paged today, so RSS is already ~12 MB; the win is load time on first grammar use, not startup) | negligible change (ESTIMATE: LTO can improve code layout slightly; strip does not affect runtime) |
| **Peak memory** | ~12.1–12.6 MiB on small runs (MEASURED) | same as (a) for the viewer path; the `gev -a` path is the same order (MEASURED PoC 12.44 MiB) | same as (a) / PoC respectively (MEASURED) | slightly lower if grammars are never loaded (ESTIMATE: the parse tables are demand-paged today, so the saving is the pages actually touched, not the whole 35 MB) | no change (MEASURED: strip/LTO do not affect RSS) |
| **Compilation time** (MEASURED clean builds) | gev 8m 05s; rrg 3m 04s | launcher ~1m 16s (MEASURED PoC) + rrg 3m 04s + viewer ~8m (MEASURED gev) — the total is the sum, but each piece builds independently and incrementally | one build per feature set; the `ai-only` build is ~1m 16s (MEASURED PoC), the `full` build is 8m 05s (MEASURED) | main binary build is faster (ESTIMATE: the C grammars move out of the main build), but the `.so` builds add their own time; net is roughly neutral | LTO adds time: rrg LTO build 2m 28s vs 3m 04s baseline on this run (MEASURED — the LTO rebuild reused cached artifacts, so this is not a clean comparison; treat LTO build cost as "somewhat slower", ESTIMATE) |
| **Distribution complexity** | Lowest: one file to ship (plus `rrg` if both ship). | Medium: 3 files to ship and keep in sync (launcher + `rrg` + viewer), plus a dispatch rule (which helper for which mode). The launcher must find its helpers (same directory / PATH). | Medium: N binaries to build, test, and publish (one per feature set); users must pick the right one. CI matrix grows. | Highest: a plugin directory, a loader, versioning between the main binary and the `.so`s, and per-platform library naming/loading (`.so` / `.dylib` / `.dll`) plus code-signing/notarisation concerns on macOS/Windows. | Lowest: a profile change + `strip` in the release pipeline. No new files. |
| **Cross-platform** | Best: a single static-ish Rust binary; the same build works on Linux/macOS/Windows (the C grammars already build on all three — the repo's CI runs Ubuntu + Windows). | Good: the launcher and helpers are all Rust binaries; the dispatch is a process spawn, which is portable. The risk is only in locating helpers (PATH / relative path), which differs slightly per platform. | Good: each feature binary is a normal Rust binary. The risk is user confusion (which binary do I need?) and the CI matrix. | Worst: dynamic loading is the least portable piece — `dlopen`/`LoadLibrary` differ, library search paths differ, and code-signing on macOS (and SmartScreen on Windows) treats a folder of unsigned `.so`/`.dll` files worse than a single signed binary. | Best: profile flags are portable; `strip` exists on all three platforms (as `strip` / the linker flag). |

### 3.1 (a) Monolithic executable (as-is)

The current shape. One file, simplest to ship and to reason about.
The cost is the size: 48.27 MB, of which ~35 MiB is grammar parse
tables that the `gev -a` path never touches. Startup is fine
(13.63 ms for `--help`), but the AI-only path pays the full binary
cost for code it never runs.

### 3.2 (b) Thin launcher + helpers (RECOMMENDED — see §4)

`gev` becomes a small launcher (~3.5 MiB, the PoC shape) that
dispatches: `gev -a <prompt>` runs the AI path in-process (no
helper needed); the viewer/editor path spawns the viewer helper;
`rrg` remains its own executable for the structural engine. Total
installed size is slightly larger than (a) (~96 MB vs ~93 MB,
ESTIMATE) because the launcher duplicates a little transport code,
but the *entry-point* size — what a user downloads and runs for
`gev -a` — drops from 48.27 MB to ~3.5 MB. Startup for `gev -a` is
~1.5 ms (MEASURED PoC). The viewer path pays one extra process
spawn (~1–2 ms, ESTIMATE). This is the only option that makes the
`gev -a` direction real without removing capability from the
viewer.

### 3.3 (c) Cargo feature-based builds

There are no `[features]` in either `Cargo.toml` today, so this
requires adding feature flags (a production-architecture change,
out of scope for this investigation — noted, not implemented).
If added, an `ai-only` feature build would be ~3.5 MiB (MEASURED
PoC) and a `full` build 48.27 MB (MEASURED). The cost is N binaries
to build, test, and publish, and user confusion about which binary
to fetch. It achieves the same size win as (b) for the AI-only
path but without the single-entry-point UX: the user must choose
the right binary up front, and a user who later wants the viewer
must fetch a different binary. (b) keeps one `gev` command that
dispatches; (c) splits the product at download time.

### 3.4 (d) Dynamically loaded grammar libraries

The grammars (~35.1 MiB) move out of the main binary into `.so` /
`.dylib` / `.dll` files loaded on demand. The main binary would be
~13 MB (ESTIMATE: 48.27 − 35.1). Total installed size is unchanged
(~48 MB, ESTIMATE) — the bytes still ship, just in more files.
The startup win is small (ESTIMATE): the parse tables are
demand-paged today, so a cold `gev --help` already only touches
~12 MiB RSS; the win would be on first grammar use and on the
download size of the *main* binary, not on total install size.
The cost is the highest of all options: a plugin directory, a
loader, main-binary/`.so` versioning, and the least portable
distribution story (code-signing/notarisation on macOS/Windows).
It also does not help the `gev -a` path specifically — the AI-only
path would still need the launcher to *not* load grammars, which
(b) already gives. **Not recommended as the next step**; it is a
real optimisation for the viewer path, but only after (b) lands
and only if the viewer binary size itself becomes the constraint.

### 3.5 (e) Release-build optimisations (MEASURED)

- **`strip`**: `rrg` −1,558,480 bytes (3.5%), `gev` −2,123,664
  bytes (4.4%), PoC −853,736 bytes (23.2%). Cheap, portable, no
  behaviour change. **Do it** (add `strip = true` to the release
  profile or strip in the release pipeline).
- **LTO (`lto = "fat"`) + `codegen-units = 1`** (MEASURED on `rrg`
  via env override, no `Cargo.toml` change): 44,583,168 →
  42,811,608 bytes unstripped (−1,771,560, 4.0%); stripped
  43,024,688 → 42,185,832 (−838,856 vs stripped baseline).
  Combined strip+LTO vs baseline unstripped: −2,397,336 bytes
  (5.4%). Build time for the LTO rebuild was 2m 28s (vs 3m 04s
  baseline) — but the LTO run reused cached artifacts, so that
  is not a clean build-time comparison; treat LTO build cost as
  "somewhat slower" (ESTIMATE). LTO does not change runtime
  behaviour.
- **`opt-level`**: `rrg` is already `opt-level = 2`; `gev` builds
  at the default `opt-level = 3` (no `[profile.release]` in
  `tui/Cargo.toml`). Raising `rrg` to 3 is a small, safe change
  (ESTIMATE: a few percent smaller/faster, not measured here).
- **`panic = "abort"`**: would remove most of `.eh_frame` /
  `.gcc_except_table` (~463 KiB `rrg`, ~753 KiB `gev`) and the
  unwinding code, but it changes panic behaviour (no unwinding,
  no `catch_unwind`). Not measured; not recommended without a
  deliberate decision, since the saving is <2% of the binary.

Combined, strip + LTO get `gev` from 48.27 MB to roughly 44–45 MB
(ESTIMATE: the rrg LTO saving was 4.0%; applying the same ratio
to gev gives ~46.3 MB unstripped, ~44.2 MB stripped — but this is
an extrapolation, not a measurement; the gev LTO build was not
run). That is a useful ~8% saving, but it does not change the
picture: the binary is still ~44 MB, of which ~35 MB is grammars.
Optimisations alone cannot deliver the lightweight AI-only path;
only removing the grammars from that path can.

---

## 4. Architectural recommendation

**Ship a thin `gev` launcher (~3.5 MiB, the PoC shape) that runs
`gev -a <prompt>` in-process and dispatches the viewer/editor to a
separate viewer executable and the structural engine to `rrg`,
all installed together; and turn on `strip` (+ LTO) in the release
profile.**

Reasons: the audit proves the binary is ~73% grammar parse tables
that the AI-only path never touches, and the PoC proves the AI-only
path needs only ~3.5 MiB (13× smaller) with the existing transport
and config. A thin launcher is the only option that makes `gev -a`
lightweight while keeping the viewer whole — feature builds split
the product at download time, dynamic grammars are the most complex
and least portable option and do not help the AI path specifically,
and release optimisations alone only shave ~8% off a 48 MB binary.
The launcher is a small, reversible step: it reuses the proven
transport, adds no new architecture to the viewer, and the helpers
stay the current binaries.

Trade-offs to accept: total installed size grows slightly (~96 MB
vs ~93 MB, ESTIMATE) because the launcher duplicates a little
transport code; the installer must keep the launcher and its
helpers together (same directory / PATH); and the viewer path pays
one extra process spawn (~1–2 ms, ESTIMATE). None of these affect
the `gev -a` path, which is the direction Jo named.

Concrete next steps (for Jo's approval, not done here):
1. Add `strip = true` (and consider `lto = "fat"`,
   `codegen-units = 1`) to the release profile — the cheapest win.
2. Extract the AI transport from `tui/src/ai.rs` into a small
   library the launcher and the viewer share (the PoC is the
   shape, not the extraction — do not copy the PoC into production).
3. Make the viewer a separate executable the launcher spawns for
   the view/edit path, keeping `rrg` as its own executable.
4. Do not pursue dynamic grammar libraries until and unless the
   viewer binary size itself becomes the constraint.

---

## 5. Methodology & reproducibility

- **Binaries:** clean `cargo build --release` in the worktree root
  (`rrg`) and in `tui/` (`gev`), branch `experiment/binary-footprint`
  @ `c36331a`, cargo/rustc 1.100.0. The PoC is
  `poc-ai-only/` in the same worktree (own `Cargo.toml`, not in any
  workspace). Build times: `rrg` 3m 04s, `gev` 8m 05s, PoC 1m 16s.
- **Sizes:** `ls -l` (file size) and `size -A` (sections). Stripped
  copies were made with `strip` to `/tmp/*-stripped` and measured.
- **Grammar attribution:** one `parser.o` per grammar under
  `target/release/build/tree-sitter-*/out/*-parser.o`, measured with
  `size` (`dec` column); section detail confirmed with `size -A`
  (e.g. C# `.rodata.ts_parse_table` 6,096,150 bytes). `cargo-bloat`
  (v0.12.1, installed to `~/.cargo/bin`) was used for the `.text`
  per-crate breakdowns (`cargo bloat --release --crates`); it
  attributes only `.text`, so it systematically under-reports the
  grammar tables (data, not functions) — the `parser.o` sum is the
  correct grammar figure. Note: `cargo bloat` rebuilds the binaries
  with debug info, overwriting `target/release/`; the worktree was
  restored to clean release builds afterwards (verified: `rrg`
  44,583,168, `gev` 48,266,104) and the startup numbers in §3 were
  re-measured on the clean builds.
- **Startup/memory:** `runs/measure_startup.py` (Python
  `subprocess` + `resource.getrusage(RUSAGE_CHILDREN)`), median of
  5 runs, wall ms and peak child RSS (MiB). No network involved.
  Network inference latency is excluded everywhere.
- **PoC verification:** `runs/mock_openrouter.py` (local SSE mock on
  127.0.0.1:8765). No real API key or network was used.
- **LTO measurement:** `CARGO_PROFILE_RELEASE_LTO=fat
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 cargo build --release`
  (env override, no `Cargo.toml` change), then `strip` on a copy.

## 6. Limitations

- The PoC was verified against a local mock, not the live
  OpenRouter API (no key in this environment). The transport is the
  same code shape as gev's, and the mock exercises request building,
  SSE parsing, delta printing, and usage reporting — but a live
  round-trip was not run.
- The gev LTO build was not run (only rrg's); the "gev ~44–45 MB
  with strip+LTO" figure is an extrapolation from rrg's measured
  4.0% LTO saving, labelled ESTIMATE.
- The (b)/(c)/(d) installed-size and startup figures that are not
  the PoC or the current binaries are ESTIMATES (labelled); only
  the PoC (~3.5 MB, ~1.5 ms) and the current binaries are MEASURED
  for those shapes.
- Peak RSS (~12.1–12.6 MiB on small runs) does not differentiate
  the options — it is dominated by the mapped binary and the Rust
  runtime, and the grammar tables are demand-paged. A larger-file
  RSS comparison was not run; it would be needed if memory (not
  size/startup) becomes the deciding factor.
- Cross-platform claims for (b)/(c)/(d) are reasoned, not measured
  — only Linux x86-64 was measured here. The repo's CI already
  covers Ubuntu + Windows for the monolith.
- `cargo-bloat`'s per-crate numbers cover only `.text` and are, in
  its own words, "a result of guesswork"; the firm attributions are
  the `parser.o` sum (grammars) and the repo Stage 0 figure (AI
  stack).
