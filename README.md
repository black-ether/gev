# rrg — folded, numbered code outlines

`rrg` prints a compact outline of a source file — its structure,
with every section labelled by the exact source lines it spans. It
was built for coding agents and small language models that cannot
afford to read a file whole: an outline costs a fraction of the
tokens and tells the reader precisely which lines are worth
fetching next. It turns out to be just as handy for a human landing
in unfamiliar code. A companion viewer, **gev**, puts the same
outline in your terminal as a foldable, coloured, editable view.

## What the output looks like

```text
$ rrg src/detect.rs
src/detect.rs
L1-17    | use crate::model::Tier;
L19-29   | pub struct Detected {
L31-40   | pub enum LangKind {
L42-54   | fn detected(lang: &str, kind: LangKind) -> Detected {
L56-123  | pub fn lookup_lang(name: &str) -> Option<(&'static str, LangKind)> {
L125-134 | pub fn from_name(name: &str) -> Detected {
L136-191 | fn from_extension(ext: &str) -> Option<Detected> {
L193-206 | fn from_filename(name: &str) -> Option<Detected> {
L208-245 | fn shebang_lang(first_line: &str) -> Option<Detected> {
L247-290 | fn sniff_content(content: &str) -> Detected {
L292-307 | pub fn detect(path: &str) -> Detected {
L309-322 | pub fn detect_with_content(path: &str, content: &str) -> Detected {
L324-454 | mod tests {
```

One header line names the file; each row under it is one section.
`L42-54` is the exact range of source lines the section spans, the
indentation shows nesting, and the text is the section's own
declaration line. This is depth 1, the default — `-d 2` unfolds one
more level. When a range looks interesting, `rrg line 42-54
src/detect.rs` prints those exact lines, in place, without leaving
the outline.

## gev — Glance, Edit, View

`gev` is the companion terminal viewer for the same outlines. It
renders inline in your terminal — no full-screen takeover, and the
final frame stays in your scrollback when you quit.

- **Glance** — the folded outline, foldable by mouse or arrow keys,
  with syntax colour throughout.
- **Edit** — press Enter on any section to edit just that section;
  Ctrl+S saves in place, byte-preserving outside the section.
  `gev-editor new <path>` starts a new file the same way (it is created on
  disk at the first save).
- **Comments** — press `m` to flip the same file to its comment
  structure: section banners and doc comments as a foldable
  outline of their own, nested by the code they sit in. If a
  file has barely any comments, gev says so instead of showing
  an empty view.
- **Find** — press `/` to search the whole file: matches light
  up, jumping to one unfolds everything around it, and `n`/`N`
  keep cycling after the search bar closes. Inside the editor,
  Ctrl+F searches just the section you are editing, and cycling
  selects each match so typing replaces it.
- **Ask** — press `a` to ask an AI model about the section at
  the cursor, in a panel at the bottom of the frame. The model
  gets the section and the file's outline, and can fetch more
  of the file itself when that is not enough. Bring your own
  key (OpenRouter by default) in `~/.config/gev/ai.toml`; with
  nothing configured, gev behaves exactly as without the
  feature. See [the AI guide](docs/tui/AI.md).
- **View** — themes: six presets (Default, Midnight, Contrast,
  Bare, Matrix, Custom) cycled live with the `t` key, or your own
  theme file at `~/.config/gev/theme.toml`. gev remembers your
  preset, compact-mode and comments-view choices between runs.

![gev showing a folded outline in the Midnight theme preset](docs/images/gev-midnight.png)

*gev in the Midnight preset.*

## Build

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # required: non-login shells may not have cargo on PATH
cargo build --release                  # the rrg CLI
cd tui && cargo build --release        # the gev-editor viewer
```

Windows: Rust via rustup + Visual Studio Build Tools with the
"Desktop development with C++" workload (the tree-sitter grammars
compile C at build time) + Git for Windows. No Python is needed to
build or test.

## Using rrg

**Outline** (the default) — one or more files, or directories
walked recursively and gitignore-aware. `-d N` sets the depth.

```sh
rrg src/detect.rs
rrg src/ -d 2
```

**Line** — print exact lines inlined in the outline, marked `>`, so
a range reads in its structural context.

```sh
rrg line 42-54 src/detect.rs
```

**Find** — search a file or directory for a regex; each match is
inlined under the section it belongs to.

```sh
rrg find 'fn detect' src/detect.rs
```

JSON output, a tree rendering, token budgets, comment handling and
tier selection are covered in the
[technical reference](docs/TECHNICAL.md).

## Language support

Outlines are extracted by three tiers over one shared section
model:

- **Tier 1 — tree-sitter grammars**, 24 language ids: rust, python,
  javascript, typescript, tsx, go, c, cpp, java, csharp, ruby, php,
  swift, scala, haskell, lua, r, shell, zig, dart, elixir, erlang,
  css, html.
- **Tier 2 — TOML profiles**, 19 languages: the 10 above that also
  ship profiles, plus perl, kotlin, clojure, julia, make,
  dockerfile, hcl/terraform, powershell and protobuf, which are
  profile-only.
- **Tier 3 — generic**, an indentation/heading fallback for
  everything else (markdown, config files, plain text, …).

gev colours all 24 tier-1 languages using the same grammars, plus
PowerShell, Julia, Terraform/HCL and Markdown through a syntect
fallback.

## Documentation

- [Technical reference](docs/TECHNICAL.md) — the full CLI
  reference, exit codes, layout, robustness notes, and the
  test/benchmark details.
- [gev theme guide](docs/tui/THEME.md) — the theme file format,
  presets and remembered choices.
- [DECISION.md](DECISION.md) — dependency and grammar choices;
  every version is pinned exactly.

## Tests

```sh
cargo test --all
```

The suite (unit, CLI integration, property and golden snapshot
tests) also runs in CI on Linux and Windows. Details are in the
[technical reference](docs/TECHNICAL.md#tests).
