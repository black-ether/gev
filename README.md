# gev + rrg — an AI terminal utility and a code-outline engine

This repository builds three executables from four standalone
Cargo packages:

- **`gev`** — a lightweight AI terminal utility. Ask a question
  from the command line, generate shell commands, and manage AI
  providers, without leaving the terminal.
- **`gev-editor`** — a terminal viewer/editor for code outlines,
  with an AI panel that can also rewrite selected code for you.
- **`rrg`** — the structural outline engine underneath both: it
  prints a compact, folded outline of a source file, every section
  labelled by the exact source lines it spans.

`gev` works on its own. Register `gev-editor` to open and edit
documents from `gev`. Install `rrg` separately for the standalone
outline CLI; the editor links its outline library. Building all
three places their binaries side by side in `target/release/`.

## gev — ask, generate, manage

```sh
gev "how do I list the five largest files here?"
gev -a "run the tests and summarise the failures"
```

`gev` sends the question to your configured AI provider and
prints the model's final answer — nothing else — to stdout.
Progress and notes go to stderr, so the answer pipes cleanly.
Exit codes are 0 (success), 1 (failure), 2 (usage error),
3 (unconfirmed shell shutdown) and 130 (interrupted). Status 3
takes precedence. Gev attempts to deliver any committed final answer
after shutdown. Each invocation starts a new conversation by default.

**Agent / shell execution.** Use `gev -a "task"` (or `--agent`) to
let an ordinary embedded ask execute commands autonomously in the
invocation directory. `-a` is an invocation-level override: it needs
no profile creation or edit and inherits the effective provider,
model, credentials and other configuration.
`gev -a --provider DeepSeek "task"` combines it with a one-off
provider choice. SHELL remains disabled by default; profiles may still
enable it permanently with `shell = true` under `[capabilities]`.
Execution requires an OpenAI-compatible Chat Completions model with native
function calling. Gev runs calls in provider order and returns bounded inline
results together before asking for the final answer.
`-a` applies only to ordinary embedded asks — it is rejected with
`-c`, `--backend daemon`, `--session` and `--detach`. When an enabled
invocation cannot attach the executor, gev reports why and continues
the ask without execution. Ctrl+C cancels an active turn.

**Shell environment filtering.** By default, shell commands run with
variables whose names end in `_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD`
(case-insensitive) removed. Provider credential variables are always
excluded and cannot be allowlisted. Each user-owned profile has an exact
name allowlist, empty by default; only profile configuration can set it.
To keep an exact variable such as `GITHUB_TOKEN` under a profile, add it
to that profile file under `~/.config/gev/profiles/`:

```toml
shell_env_allow = ["GITHUB_TOKEN"]
```

(A comma-separated string such as `shell_env_allow = "GITHUB_TOKEN"`
also works; names are exact, with no wildcards.) Resumed sessions keep
the environment rules they started with. This reduces exposure but is
not a sandbox — shell commands still run with your account's privileges
and can read files and other resources.

**Document context.** Pipe text in, or point at a file, and the
question is asked about that document. A `--file` document is read
once into a snapshot and sent as plain text, with the file extension
(or `text`) as the language; the CLI never invokes `rrg`.

```sh
git log --oneline -20 | gev "summarise these commits"
gev --file src/main.rs "where is the config loaded?"
```

`--provider <name>` and `--model <id>` override the configured
choice for one invocation only; they never rewrite your settings.

**Command generation.** `gev -c` prints one shell command for an
instruction, in the dialect of the shell you are actually running
(parent-process detection, with `--shell <name>` to override). It
never executes the command. On a terminal, the command is also
copied to your clipboard.

```sh
gev -c "find every TODO older than the last release"
gev -c "compress this directory" --shell pwsh
```

**Providers.** `gev model` shows and changes the active provider
and model (an interactive picker on a terminal), `gev model add`
walks through first-run setup, and `gev model list` / `use` /
`rm` / `key` cover the rest. Providers are OpenAI-compatible
endpoints; the shipped default is OpenRouter. Credentials are
stored bound to their endpoint's origin, in the OS credential
store or — only with your explicit consent — a
restricted-permissions plaintext file, per the policy in
`~/.config/gev/ai.toml`; a provider whose credential is rejected
blocks the send rather than silently falling back to another
provider.

**Research logging.** Embedded asks record by default only when effective
SHELL is enabled (including `gev -a`). Built-in default asks and
command generation (`gev -c`) leave recording off by default. Use a
leading `--log` to record an invocation. Logs retain prompts, document
context, requests, responses, usage and internal execution details
(dispatch IDs, capture completeness and cleanup status) under
`~/.gev/sessions` by default. A nonblank `GEV_AI_LOG_DIR` takes
precedence over `log_dir` in `ai.toml`. Empty values for either count as
unset and fall through to `~/.gev/sessions`.

**Editor.** `gev open <path>` and `gev new <path>` run the registered
`gev-editor` extension and propagate its exit code. You can also
run `gev-editor` directly.

**Extensions.** Local executable packages are managed with one
lifecycle — `gev ext install <directory> [--inherit-env]`,
`gev ext list`, `gev ext run <id> <command>` and
`gev ext remove <id>`. `gev ext list` shows every registration in
ID order with its package version, contract, commands and whether
package validation passed (`launchable: yes` — validation, not a
guarantee the child will run), including a diagnostic for a
damaged registration.
An extension runs with an empty environment unless you explicitly
grant your ambient environment with `--inherit-env`. Migrating an
existing editor setup means registering it once with
`gev ext install <editor-package> --inherit-env` and checking
`gev ext list` shows `gev-editor … launchable: yes`. The full
lifecycle, diagnostics and migration steps are in the
[extension user guide](docs/extensions/README.md); the design is
specified in [A8J.md](docs/extensions/A8J.md).

## gev-editor — Glance, Edit, View

`gev-editor` renders rrg outlines inline in your terminal — no
full-screen takeover, and the final frame stays in your
scrollback when you quit.

- **Glance** — the folded outline, foldable by mouse or arrow
  keys, with syntax colour throughout.
- **Edit** — press Enter on any section to edit just that section;
  Ctrl+S saves in place, byte-preserving outside the section,
  Esc discards. **Ctrl+Z** undoes, including across a save;
  Ctrl+Shift+Z / Ctrl+Y redo. `gev-editor new <path>` starts a
  new file the same way (created on disk at the first save).
- **Comments** — press `m` to flip the same file to its comment
  structure as a foldable outline of its own.
- **Find** — press `/` to search the whole file; inside the
  editor, Ctrl+F searches just the section you are editing.
- **Ask and rewrite** — press `a` to ask an AI model about the
  section at the cursor or a selection, in a panel at the bottom
  of the frame. The model gets the context selected by the
  configured context policy. Ask for a rewrite on a selection and a clean reply
  lands as an unsaved draft in the editor — Ctrl+S commits it,
  Esc throws it away. Bring your own key (OpenRouter by default)
  in `~/.config/gev/ai.toml`; with nothing configured, the editor
  behaves exactly as without the feature. See
  [the AI guide](docs/tui/AI.md).
- **View** — themes: six presets (Default, Midnight, Contrast,
  Bare, Matrix, Custom) cycled live with the `t` key, or your own
  theme file at `~/.config/gev/theme.toml`. Your preset,
  compact-mode and comments-view choices are remembered between
  runs.

![gev-editor showing a folded outline in the Midnight theme preset](docs/images/gev-midnight.png)

*gev-editor in the Midnight preset.*

## rrg — folded, numbered code outlines

`rrg` prints a compact outline of a source file — its structure,
with every section labelled by the exact source lines it spans.
It was built for coding agents and small language models that
cannot afford to read a file whole: an outline costs a fraction
of the tokens and tells the reader precisely which lines are
worth opening next. It is just as handy for a human landing in
unfamiliar code.

```text
$ rrg src/detect.rs
src/detect.rs
L1-17    | use crate::model::Tier;
L19-29   | pub struct Detected {
L31-40   | pub enum LangKind {
L42-54   | fn detected(lang: &str, kind: &LangKind) -> Detected {
L56-123  | pub fn lookup_lang(name: &str) -> Option<(&'static str, LangKind)> {
```

One header line names the file; each row under it is one section.
`L42-54` is the exact range of source lines the section spans,
the indentation shows nesting, and the text is the section's own
declaration line. This is depth 1, the default — `-d 2` unfolds
one more level. When a range looks interesting, `rrg line 42-54
src/detect.rs` prints those exact lines, in place, without
leaving the outline.

**Outline** (the default) — one or more files, or directories
walked recursively and gitignore-aware. `-d N` sets the depth.
**Line** — print exact lines inlined in the outline, marked `>`.
**Find** — search a file or directory for a regex; each match is
inlined under the section it belongs to.

```sh
rrg src/detect.rs
rrg src/ -d 2
rrg line 42-54 src/detect.rs
rrg find 'fn detect' src/detect.rs
```

JSON output, a tree rendering, token budgets, comment handling
and tier selection are covered in the
[technical reference](docs/TECHNICAL.md).

## Language support

Outlines are extracted by three tiers over one shared section
model:

- **Tier 1 — tree-sitter grammars**, 24 language ids: rust,
  python, javascript, typescript, tsx, go, c, cpp, java, csharp,
  ruby, php, swift, scala, haskell, lua, r, shell, zig, dart,
  elixir, erlang, css, html.
- **Tier 2 — TOML profiles**, 19 languages: the 10 above that
  also ship profiles, plus perl, kotlin, clojure, julia, make,
  dockerfile, hcl/terraform, powershell and protobuf, which are
  profile-only.
- **Tier 3 — generic**, an indentation/heading fallback for
  everything else (markdown, config files, plain text, …).

gev-editor colours all 24 tier-1 languages using the same
grammars, plus PowerShell, Julia, Terraform/HCL and Markdown
through a syntect fallback.

## Build

The packages are standalone (no Cargo workspace) but share one
target directory, so a full build drops all three binaries in
`target/release/`:

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # non-login shells may not have cargo on PATH
cargo build --release                  # rrg
(cd ai  && cargo build --release)      # gev-ai (library)
(cd cli && cargo build --release)      # gev
(cd tui && cargo build --release)      # gev-editor
```

Windows: Rust via rustup + Visual Studio Build Tools with the
"Desktop development with C++" workload (the tree-sitter grammars
compile C at build time) + Git for Windows. No Python is needed
to build or test.

## Tests

Run per package; CI runs the suites on Windows, Linux and both macOS architectures:

```sh
cargo test --all                 # in ., ai/, cli/ and tui/
```

The suites are unit, integration, property and golden-snapshot
tests, plus CI steps that keep the AI library's and the CLI's
dependency closures free of the editor, rrg and tree-sitter
crates. Details are in the
[technical reference](docs/TECHNICAL.md#tests) and
[engineering reference](docs/ENGINEERING.md).

## Documentation

- [MAP.md](MAP.md) — current package ownership, source entry points
  and component relationships.
- [docs/ENGINEERING.md](docs/ENGINEERING.md) — engineering invariants
  and the failures behind them; consult the relevant sections before
  changing affected code.
- [Extension user guide](docs/extensions/README.md) — installing,
  listing, running and removing extensions, reading `gev ext list`
  diagnostics, and migrating the editor to a registration.
- [Technical reference](docs/TECHNICAL.md) — the full rrg CLI
  reference, exit codes, layout, robustness notes, and the
  test/benchmark details.
- [gev theme guide](docs/tui/THEME.md) — the theme file format,
  presets and remembered choices.
- [AGENTS.md](AGENTS.md) — standing rules for agents working on
  this repository.
- [docs/archive/](docs/archive/) — historical checkpoint
  records, the early-development documents (assumptions,
  decisions, the P6 report) and superseded plans. Reference
  material, not current documentation.
