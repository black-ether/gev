# Architecture — rrg / gev

> Historical snapshot. Consult [MAP.md](../../MAP.md) and
> [ENGINEERING.md](../ENGINEERING.md) for current architecture and contracts.

This document uses the A8i.1 baseline (commit `154a6a4`) with
the executable routing and discovery changes through A8j.2. It is the onboarding
reference for a new contributor or coding agent: what the packages
are, where the boundaries sit, which invariants are load-bearing, and
where in the source each behaviour lives. Behavioural history and
rationale live in the `*-RECOVERY.md` records at the repo root and in
`docs/TECHNICAL.md`; this file is about structure, not history.

Conventions used below: a claim that could not be confirmed in the
source at this tip is marked *(not verified in source)* rather than
asserted.

---

## 1. The system in one paragraph

Three executables share one AI engine. `rrg` extracts a folded,
numbered structural outline of a source file (tree-sitter based).
`gev-editor` is the interactive TUI: outline viewer, section editor,
and AI panel. `gev` is a lightweight command line that answers
questions (and generates shell commands) through the same engine,
provider configuration, state and credential store as the editor —
without linking any editor or parsing machinery. The engine,
`gev-ai`, is a standalone library crate that both AI hosts link and
that is forbidden, by CI, from depending on anything above it.

## 2. Packages and dependency graph

The repo holds **four standalone Cargo packages and no workspace**.
Each builds and tests independently (`cargo test --all` in each
directory). All dependencies are pinned exactly (`=x.y.z`).

| Package | Dir | Kind | Produces | Depends on |
|---|---|---|---|---|
| `rrg` | `.` | lib + bin | `rrg` binary, `rrg` lib crate | tree-sitter grammars, clap, serde, rayon, … |
| `gev-ai` | `ai/` | lib only (`gev_ai`) | — (internal library, no binary, no user-facing surface) | serde, serde_json, toml, ureq (rustls), keyring / keyring-core; windows-sys on Windows |
| `gev` (package `gev`) | `tui/` | lib + bin | **`gev-editor`** binary | `rrg` (path), `gev-ai` (path), ratatui, crossterm, syntect, tree-sitter (highlighting), ureq, keyring |
| `gev-cli` | `cli/` | bin only | **`gev`** binary | `gev-ai` (path) **only**, plus crossterm, serde_json, and windows-sys on Windows |

Dependency direction (arrows point at the dependency):

```
gev-editor (tui/) ──► rrg (lib)
      │
      └────────────► gev-ai (ai/) ◄──── gev (cli/)
```

Hard rules of the graph:

- **`gev` (the CLI) never links `rrg`, the editor, tree-sitter,
  the `ratatui` facade, `ratatui-widgets` or syntect.** Its entire
  dependency surface is the manifest in `cli/Cargo.toml`: `gev-ai`,
  `crossterm` (raw mode for masked key entry and the `gev model`
  picker), `serde_json`, and on Windows `windows-sys` (ToolHelp
  parent-process snapshot; Win32 clipboard). Since Jojo's
  2026-12-11 session-wall decision (route 4), `ratatui-core` and
  `ratatui-crossterm` — the split crates the facade itself is
  built from — are additionally approved for a future wall mode,
  so a widget written once against ratatui-core can render in both
  binaries; they join the manifest when that mode lands, and the
  facade and its stock-widget crate remain forbidden. When the
  CLI needs an outline it runs the `rrg` **binary** as a
  subprocess (§8); when it needs the editor it
  delegates to the `gev-editor` **binary** (§9). Both are process
  boundaries, never links.
- **`gev-ai` depends on nothing in this repo.** It must stay
  independent of the viewer's model, ratatui/crossterm, the `rrg`
  library, tree-sitter and syntect (`ai/src/lib.rs` module docs).
  Hosts hand it plain data: paths, resolved config, and a
  `HostDocument` (§5).
- **The editor is the only package that links both** `rrg` and
  `gev-ai`. `tui/src/ai.rs` is its shim module over `gev_ai`
  (re-exports plus editor-side glue); panel code lives in
  `tui/src/app/ai_panel.rs`.
- **CI enforces the boundary on the resolved closure**, not just the
  manifest: `.github/workflows/test.yml` runs `cargo tree` for
  `gev-ai` and `gev-cli` and fails the build if `rrg`, `gev`,
  `syntect`, or any `tree-sitter*` crate appears in the transitive
  closure — and likewise for any `ratatui`-family crate, with two
  named exceptions for `gev-cli` only: `ratatui-core` and
  `ratatui-crossterm` (Jojo, 2026-12-11, session-wall route 4).
  For `gev-ai`, `crossterm` and every ratatui-family crate remain
  forbidden without exception.

### Shared target directory

There is no workspace, but repo-root `.cargo/config.toml` sets
`[build] target-dir = "target"`. A relative `target-dir` in a config
file resolves against the parent of the `.cargo` directory, so every
package — built from any directory — drops its artifacts into
`<repo>/target/`, and a release build leaves `gev`, `gev-editor` and
`rrg` side by side in `<repo>/target/release/`. The CLI can discover a sibling
`rrg` there (§9). Editor commands resolve through the registry.

## 3. Process model

Three processes, three roles:

- **`rrg`** — batch CLI. Reads files, prints an outline (text or
  `--json`), exits. Also used as a subprocess by `gev` (§8) and as a
  library by `gev-editor`.
- **`gev-editor`** — interactive TUI. Owns the terminal while it runs.
  Long-lived; holds the document, the outline, edit sessions and one
  AI conversation (in memory only, per file).
- **`gev`** — one-shot CLI. Each invocation is a fresh process: parse
  argv, resolve config, run at most one AI turn (plus its NEED
  rounds), print the final answer, exit. **No state is shared between
  invocations** — no history, no session file; the only persistence
  is the shared config/state/credential files (§7).

`gev` invokes the editor and `rrg` by argv. See §9 for the
extension launcher and structural executable discovery.

## 4. `rrg` — the outline engine (root package)

Entry: `src/main.rs` → `rrg::cli::parse()` / `rrg::cli::run()`
(`src/cli.rs`, clap derive). Grammar: the outline command is the
default (paths + options, `-d/--depth`, `--json`, `--stats`, …); the
only subcommands are **`line`** (fetch lines/a section by spec) and
**`find`** (search). There is no `get` subcommand at this tip —
stale mentions of `rrg get` survive in the `src/lib.rs` header
comment and one usage string in `src/cli.rs`; the `Command` enum has
only `Line` and `Find`.

Pipeline modules (`src/`):

- `detect.rs` — language identification by extension/name, and the
  tier each language gets.
- `tier1.rs` / `tier2.rs` / `tier3.rs` — the three extraction tiers.
  `model::Tier` records which produced an outline: `Treesitter`,
  `Profile` (declarative profiles in `profiles/*.toml`, regex-driven,
  for languages without a grammar: PowerShell, Julia, HCL, Markdown,
  JSON/YAML/TOML, SCSS/LESS, …), or `Generic`.
- `rules.rs` — per-language comment syntax, section rules, and
  `fnv1a_hex` (the content hash used in JSON output and by the
  editor's save guard).
- `tree.rs`, `lines.rs`, `model.rs` — section tree construction and
  the `Section` model (kind, description, 1-based inclusive line
  range, optional authoritative byte span from the tree-sitter tier,
  attached comment with `CommentOrigin`).
- `output.rs` — text and JSON renderers.
- `extract/` — the comment-extraction modules ported for the
  editor's comments view: `extract/comments.rs` (Module B:
  `extract_comments` → `CommentExtraction` of `CommentBlock`s and
  `SectionCandidate`s, with line classification and comment roles),
  `extract/stats.rs` (Module C: comment statistics), `extract/common.rs`
  (shared coordinates). These are deliberately separate from the CLI
  pipeline and the `Section` hierarchy.

Languages with tree-sitter grammars (pinned in the root
`Cargo.toml`): Rust, Python, JavaScript, TypeScript, **TSX** (a
dedicated language id `tsx`, routed to `LANGUAGE_TSX` — see
`detect.rs`), Go, C, C++, **CSS** (`tree-sitter-css`), **HTML**
(`tree-sitter-html`; outlines by element nesting, script/style
contents stay plain), Java, C#, Ruby, PHP, Swift, Scala, Haskell,
Lua, R, Bash ("shell"), Zig, Dart, Elixir, Erlang. Kotlin is
classified `LangKind::Grammar` in `detect.rs` but has no grammar
crate in the manifest — treat its exact production path as
*(not verified in source)* beyond the classification.

The JSON outline contract matters beyond `rrg` itself: it carries
each section's line range and the file's FNV-1a content hash and
total line count — the fields `gev` verifies against its snapshot
(§8).

## 5. `gev-ai` — the shared AI engine (`ai/`)

A strictly internal library: no binary, no command surface. Modules
(`ai/src/`):

| Module | Responsibility |
|---|---|
| `client.rs` | Provider config model (`Provider`, `AiConfig`, `AiProviders`), resolution, the OpenAI-compatible streaming transport (ureq, SSE), model discovery, the NEED parser, freshness comparison, credential resolution and origin parsing |
| `session.rs` | `Session`: conversation lifecycle, send/dispatch, the NEED loop, caps, cancellation |
| `context.rs` | Context policies and message builders (`context_message`, `folded_context_message`, `view_context_message`, `system_content`) |
| `retrieval.rs` | NEED fetch execution against the host's `HostDocument` trait |
| `aistate.rs` | The AI slice of `state.toml` (`AiSlice`) |
| `statefile.rs` | Shared state-file transaction machinery both owners use |
| `persist.rs` | Locked, atomic read-modify-write file transactions (sidecar lock, fresh read inside the lock, temp + fsync + rename) |
| `spanwrite.rs` | Span-scoped edits of individual `[[providers]]` entries in `ai.toml`, parser-verified before writing |
| `manage.rs` | Provider management operations: add / edit / remove / rename / select, credential-id generation — the one implementation both hosts present |
| `gevcard.rs`, `gevcard/` | Credential storage: file backend, `keyring.rs` backend, `policy.rs` ([gevcard] policy + setup), `winacl.rs` (Windows ACLs for the file backend) |
| `paths.rs` | The one home/config path resolution chain (config dir, `ai.toml`, `state.toml`, `theme.toml`, gevcard path) |
| `ailog.rs` | The research logger (`AiLogger`): JSONL records, secret redaction set, OFF unless a log directory is configured |

### 5.1 Provider resolution

Config comes from two files (§7): provider *definitions* in
`ai.toml` (`[[providers]]`, plus fallback definitions that live in
state), and the *selection* in `state.toml`'s AI slice.

The one assembly every host uses (`client.rs`):

- `AiProviders::load_from(path)` / `from_toml_str` — parse `ai.toml`.
- `AiProviders::merged_with_state(&AiSlice)` — merge definitions
  with the complete state slice: fallback definitions **and removal
  blocks** alike. The merge primitive is crate-private precisely so
  the security-sensitive block threading cannot be omitted by a host.
- `AiProviders::resolve_for_use(&AiSlice) -> AiConfig` — the thin
  form: the single effective config for the current selection.
  (`resolve(...)` / `config_for(...)` are the lower-level pieces;
  `blocked_config(...)` builds the stand-in for a blocked selection.)

Semantics that are load-bearing:

- A **rejected selected provider blocks**: if the selected provider's
  definition is invalid (e.g. a bad `auth` value) or a removal block
  covers it, resolution yields a config carrying a
  `SelectionBlock`, and `Session::send` refuses with
  `Refusal::SelectedProviderRejected` before any endpoint, key or
  model is consulted. There is never a silent substitution of another
  provider.
- Auth is explicit per provider: `AuthMethod::{Env, Stored, None}`
  (`client.rs::interpret_auth`); when the `auth` field is absent it is
  derived from the legacy shape. An explicitly invalid value is
  rejected strictly.
- The shipped default is `Provider::default_openrouter()`: name
  `OpenRouter`, endpoint `https://openrouter.ai/api/v1`, auth
  `Stored`, credential id `openrouter-main`
  (`client.rs::DEFAULT_CREDENTIAL`). Presets are exactly two —
  OpenRouter and Custom (`PROVIDER_PRESETS` in
  `tui/src/app/ai_panel.rs`; the CLI's first-run flow offers the same
  choice).

### 5.2 The Session lifecycle

`session::Session` is the engine-owned conversation state: the
installed `AiConfig` snapshot, history, the in-flight request, NEED
counters, the soft-cap gate, and the logging group. Host contract:

- `Session::new()`, then `set_config(AiConfig)` with the host's
  resolved config, `attach_store(Arc<dyn CredentialStore>)` for
  `stored` providers, and optionally `attach_logger(...)`.
- `set_system_prompt(String)` — host-prompt substitution. The
  **editor never calls it**: its dispatches build the system message
  from the config via `context::system_content` (the document
  protocol core for the configured `ContextPolicy`, plus
  `system_prompt_extra`). The **CLI always calls it**: with
  `CLI_SYSTEM_PROMPT` — a dedicated **blank** prompt (`""`) for
  questions, or its own command prompt for `-c` (§6.4).
- `send(question, messages, target) -> SendOutcome` — the host
  assembles each send's messages (context policy products, §5.4);
  the session runs, in order: the selection-block refusal, the
  one key resolution for the turn (the resolved value is what
  dispatch sends, and is registered with the logger's redaction set
  first), the no-model refusal, and the soft-cap gate
  (`SOFT_CAP_TOKENS = 8_000` estimated tokens: first send returns
  `SendOutcome::CapWarning` and arms the warning; the confirming
  second send proceeds). A committed send starts the log turn,
  pushes the question onto history, and dispatches.
- `poll(&dyn HostDocument) -> Vec<Outcome>` — the event drain. The
  session owns stream accumulation, finish logic and the NEED
  machinery, and returns ordered presentation outcomes
  (`Outcome::AnswerDelta`, `AnswerCompleted { disposition, .. }`,
  `Notice`, `TurnEnded`, fetch outcomes) which the host applies
  verbatim. The editor calls it from its event loop; the CLI calls
  it in a blocking loop (5 ms sleep, 300 s deadline) and prints only
  a committed `Final` answer.
- `cancel() -> CancelReport` and `reset()` are session-owned.
  History rules: a NEED reply is protocol output, never history as
  an answer (`AnswerDisposition` distinguishes `Final` from NEED
  replies); per-file, in-memory only in the editor; nonexistent
  across CLI invocations.

Transport (`client.rs`): `spawn_request` runs the streaming
chat-completions call on a worker thread over blocking ureq; events
arrive on a channel; a cancel flag stops the worker at the next
chunk boundary. Request bodies are built by `build_request_body` —
exactly `model`, `messages`, `stream: true`,
`stream_options: { include_usage: true }`. **No top-level
OpenRouter `usage` extension field is ever sent** (it was dropped
for all providers: some hosts reject the unknown field, and
OpenRouter returns usage/cost without it); `include_usage` is a
separate, standard ask and stays.

### 5.3 The NEED protocol

Retrieval is a plain-text protocol — it works on models without
tool use. The system prompt tells the model it may end a reply with
one `NEED:` line instead of an answer:

```
NEED: section "<breadcrumb path>"
NEED: lines <a>-<b>        (or a single line number)
NEED: find "<term>"
```

- `client::parse_need(reply)` scans the whole reply for the first
  `NEED:` line; a reply containing one is a request, not an answer.
  Malformed lines parse to `None` and the reply is shown as-is.
- `Session::poll` detects it on completion: if
  `fetch_rounds < MAX_FETCH_ROUNDS` (**4**), it runs the fetch and
  redispatches with the fetched text appended; the NEED reply that
  would exceed the cap sets `must_answer`, and the next reply is
  final even if it contains a NEED line. Token accounting is
  cumulative across the turn's rounds.
- `retrieval::fetch(doc, &need)` resolves against the host's
  **current document only**, through the narrow trait
  `retrieval::HostDocument` — three methods and nothing more:
  `source_lines()`, `section_entries()` (flat `SectionEntry`
  breadcrumb + line range list, built by the host at call time),
  `find_match_lines(term)`. The engine never sees the host's
  document model, tree, or filesystem. Fetches return exact local
  text, labelled (`[gev fetched: lines a–b]`, …).
- Host implementations: the editor's `PanelDocument`
  (`tui/src/app/ai_panel.rs`, over its live lines/sections/find);
  the CLI's `SnapshotDoc` (§8) and `EmptyDoc` (no document: every
  NEED resolves against emptiness).

### 5.4 Context policies

`client::ContextPolicy::{View, Folded, Full}` (parsed from
`ai.toml`'s `context_policy`) selects how much of the document the
first message carries; the builders live in `context.rs` and are
shared by both hosts:

- `Full` — `context_message`: the whole file source plus the target.
- `Folded` — `folded_context_message`: the folded outline (section
  ranges + titles) as the view; the target section's source included.
- `View` — `view_context_message`: what the viewer currently shows.

`context::protocol_core(policy)` produces the matching system-prompt
core (the NEED instructions are part of it); `subtract_visible`
keeps already-sent ranges out of later messages. The CLI's document
turns use the same builders over the snapshot (§8); a bare CLI
question sends the question alone.

### 5.5 The freshness gate (A8d)

A session's installed config is a snapshot; another process can
change the underlying files afterwards. Both hosts therefore
re-resolve at the true dispatch boundary and compare with
`client::freshness_change(installed, fresh) -> Option<FreshnessChange>`
— a field-scoped comparison of exactly six security-relevant fields,
in this order:

1. removal blocks covering the selection (`ProviderBlocked`),
2. selected provider identity (`ProviderChanged`),
3. the **full endpoint** — the whole `base_url` string, origin *and*
   path (`EndpointChanged`),
4. authentication method (`AuthChanged`),
5. credential reference — the stored credential id, and the env var
   name an `env` provider resolves through (`CredentialChanged`),
6. the effective model (`ModelChanged`).

Any difference **refuses the turn before transmission**, names the
change, and never substitutes or prompts: the fresh values are
adopted, if at all, by the host's ordinary re-resolution for the
*next* turn. Non-security fields (`system_prompt_extra`,
`context_policy`) are deliberately not compared, and a change to any
*other* provider cannot register, because both inputs are
single-provider resolutions of the same selection.

Placements:

- Editor: `ai_freshness_gate()` at the top of `ai_send`
  (`tui/src/app/ai_panel.rs`) — both the first Enter and the
  cap-confirming second Enter pass through it. A state file that
  cannot be re-read reliably fails the gate closed (the blocked
  stand-in is installed; the send refuses).
- CLI: `verify_fresh_before_dispatch()` inside
  `dispatch_after_prepare()` (`cli/src/main.rs`) — between `prepare`
  (setup + resolution) and `run_turn`, for both the ask and `-c`
  routes.

Documented non-guarantees (accepted, named in `docs/archive/checkpoints/A8D-RECOVERY.md`): a
change landing between the check and the request reaching the wire,
and a change landing mid-turn (NEED rounds reuse the turn-start
verified config; the next turn catches it).

### 5.6 Model discovery and capabilities

`client::list_models` (blocking) / `spawn_models` (threaded, for the
editor) fetch the provider's model list; `parse_models` keeps, per
model, the reported `context_length` and the `vision` / `tools`
capability flags in `ModelInfo`. `ModelInfo::capability_annotation()`
is the **one shared formatter** — e.g. `128k ctx · vision · tools`
(context length via `format_context_length`) — rendered identically
in the CLI's `gev model` picker and the editor's Ctrl+P dropdown.
Nothing is guessed: a capability appears only when the provider
reported it.

## 6. `gev` — the lightweight CLI (`cli/`)

`cli/src/main.rs` collects native argv and resolves the route in
`run_invocation`. The AI branch converts arguments to text and validates
its grammar before collecting piped stdin. Registered commands forward
their native argv tail through `cli/src/extensions.rs`.

### 6.1 Routing

`run_invocation` dispatches on the first token:

| First token | Route |
|---|---|
| `--help` / `-h`, `--version` (sole argument) | print and exit 0 |
| `open`, `new` | dispatch the matching command of the registered `gev-editor` (§9) |
| `ext` | run an explicitly named extension command |
| configured alias | dispatch its registered extension command after built-ins, **before** ordinary question routing — an alias shadows a question starting with that word |
| `model` | the `gev model` surface (§6.3) |
| `config` | **removed, not aliased**: usage error (exit 2) pointing at `gev model` |
| anything else | the ask route (§6.2) — including bare `gev` |

There is **no `ask` verb** and **no `--` delimiter mechanism**:
`gev "question"` is the only direct AI form. A `--` token inside the
ask grammar is an ordinary unknown-flag/flag-in-question usage
error.

### 6.2 The ask route

Grammar (`parse_ask_args`, pure — no I/O): the **flag region leads**.
Recognised leading flags, any order: `--log` (no value), `--file
<path>`, `--provider <name>`, `--model <id>` (a repeat's last value
wins). The first non-flag token starts the question; every remaining
token joins it; a `--…` token after the question has started is a
usage error. `--provider`/`--model` are **invocation-local**: they
select for this invocation only, never write state, and never fall
back to another provider if unusable.

**Path-like guard** (`path_like_input` / `token_is_path_like`): a
single path-like question token, or a first-and-second-both-path-like
pair, is rejected with exit 2 and the hint `gev open <path>`. A token
is path-like if it contains `/` or `\`, ends in a known extension
(the CLI's own local `KNOWN_EXTENSIONS` list — deliberately *not*
shared with `rrg`), or names an existing path. The guard is local
and pure: a mistyped path must never become a paid API request, and
there is no override.

**Pipes** (`ask_route`): piped stdin is resolved in exactly one of
three ways —

- question tokens + pipe → the pipe is the **document** context;
- no question tokens + pipe → the pipe **is the question**;
- `--file` + content-bearing pipe → usage error (exit 2): one
  document source only.

No question from any source → help text, exit 2.

**First-run setup**: from a clean config home (or a configured
provider whose credential is missing), the ask runs the
provider-driven setup dialogue *first* (`prepare`), over the same
`gev-ai` management/gevcard surfaces the editor uses, then answers
the original question in the same invocation. Setup needs a
terminal: with stdin/stderr not a TTY it refuses by name and sends
nothing. The CLI add flow asks name → endpoint → key → model and
**never asks an auth type** — a CLI-added provider is Stored auth
with a generated credential id (§7.3). Piped content is never
consumed as a prompt or credential answer.

**Output contract**: stdout carries **only** the committed final
answer, buffered whole — no streamed deltas, no NEED text.
Progress, notices and errors go to stderr. Exit codes: **0**
success, **1** runtime failure (refusals, network, missing
companion), **2** usage error, **130** interrupted (the 130 is
stated in the help text; no explicit 130 return was found in the
route code — interruption normally arrives as SIGINT termination of
the process itself — *mechanism not verified in source* beyond the
documented contract).

**Logging**: OFF by default — without `--log` no logger exists and
no log file is ever created. `--log` attaches the editor's machinery
(`gev_ai::ailog::AiLogger`, via `attach_cli_logger`) with the same
directory resolution (`log_dir` in `ai.toml` or `GEV_AI_LOG_DIR`);
if no directory is configured it warns on stderr and asks unlogged.

### 6.3 `gev model`

The whole configuration surface (the planned `gev config` was cut
down to this). Dispatch: `model` → `model_command`. Forms:

| Form | Behaviour |
|---|---|
| `gev model` | On a TTY with an existing config: the interactive picker (`ModelPicker`, crossterm raw mode, rendering on stderr). Otherwise: plain status report |
| `gev model list` | all providers with selection and capabilities |
| `gev model use <name> [model]` | select a provider (and optionally its model) — `manage::select_provider` + state write |
| `gev model add` | the first-run-style add flow (Stored only, see §6.2) |
| `gev model rm <name>` | remove a provider (records a removal block for the selection; the aftermath line names the endpoint) |
| `gev model key <name>` | replace/inspect the provider's credential |

All forms are presentation over `gev_ai::manage` operations — the
same ones the editor drives. Endpoint URLs are deliberately absent
from status/list/picker rows and from picker filter matching; they
appear only where they are a *consequence report*: the freshness
refusal (§5.5) and the `rm` aftermath line.

### 6.4 `gev -c` — command generation

`gev -c "instruction"` prints **one** shell command for the
instruction and **never executes it** — there is no code path from
the generated text to a shell. Grammar (`parse_command_args`): `-c`
is recognised only while the leading flag region is being scanned
(`--log`, `--provider`, `--model`, `--shell` may precede it; flags
may also follow the instruction); it takes exactly one instruction
token; `--file` with `-c` is a usage error, and a content-bearing
pipe beside `-c` is a usage error. A `-c` after a question token is
just question text. The route rides the ask path wholesale —
`prepare`, invocation-local overrides, the freshness gate
(`dispatch_command_after_prepare`), the `--log` opt-in — with its
own system prompt (`command_system_prompt`) naming the target shell
dialect, delivered through `Session::set_system_prompt`.

**Shell selection** (`resolve_command_shell`), precedence:

1. explicit `--shell <name>` (supported: `powershell, pwsh, cmd,
   bash, sh, zsh, fish`),
2. the recognised **immediate parent process**
   (`parent_shell` → `shell_dialect_for_parent_name`),
3. environment detection (`detect_shell`),
4. platform fallback (Windows PowerShell 5.1; `sh` on Unix).

Windows PowerShell 5.1 and PowerShell 7 (`pwsh`) are **distinct
dialects** (`ShellDialect::PowerShell51` / `PowerShell7`) — their
syntax genuinely differs. The basis (explicit / parent / detected /
fallback) is printed on the progress line. Parent detection is
platform-specific:

- **Windows**: one ToolHelp snapshot (`parent_exe_name`,
  `windows-sys` `Win32_System_Diagnostics_ToolHelp`) — our entry
  gives the parent pid, the parent's entry gives its name, from the
  same point-in-time view; no handle to the parent is opened.
- **Linux**: std-only `/proc`.
- **macOS**: none — the env layer alone decides.
  Detection inspects the immediate parent only (never walks
  ancestry) and can never make `-c` fail: every failure falls
  through to the env layer. Env detection on Windows reads
  `PSModulePath` footprints (PowerShell 7 vs 5.1) then `COMSPEC` →
  cmd; on Unix, the `$SHELL` basename.

**Reply cleaning** (`clean_command_output`): `strip_think_blocks`
removes think-tag blocks first, then one surrounding fenced block is
unwrapped. A reply that cleans to empty is the named failure
`gev: the model returned no command` (exit 1, nothing printed,
nothing copied).

**Clipboard**: after a successful `-c` *on a real terminal*, the
cleaned command is also copied. The seam reports success honestly,
and the wording differs by platform because the mechanisms differ:

- **Windows**: the Win32 clipboard API
  (`windows_set_clipboard_text`: `OpenClipboard` /
  `SetClipboardData(CF_UNICODETEXT)`, bounded retry — 5 attempts,
  50 ms apart). "Copied" prints only on actual success; failure gets
  its own note; the exit code stays 0 either way.
- **Linux/macOS**: an OSC 52 sequence emitted on **stderr** (so
  stdout stays the bare command). There "success" means *emitted*,
  not confirmed — OSC 52 is fire-and-forget and a terminal (e.g.
  mintty with its default settings) may silently drop it.
- Off a terminal (pipe, redirect, captured output) no copy is
  attempted at all.

### 6.5 `gev ext` — the extension lifecycle

`extensions.rs::run` owns four verbs over the registry described
in §9 and the [extension specification](../extensions/A8J.md):
`install` and `remove` (in `extensions/install.rs`), `run`
(dispatch, §9), and `list`. `list` is a pure report: it resolves
the registry through the same checked `registry_path` (an absent
registry is an empty list, exit 0), holds the same stable
`.registry.lock` sidecar while enumerating, and considers only
directory names that pass `valid_id` — which excludes the lock
sidecar and the `.install-…` / `.remove-…` staging names. Entries
print in ID order, one line each, on stdout: ID, the manifest's
retained package `version` and `contract`, the declared commands,
and launchability. Launchability is decided by the *same*
`load_manifest` + `launch_check` code dispatch uses (manifest
valid and matching the directory, target support, native
executable, every resource, a well-formed inheritance approval),
minus the data-directory creation and the spawn; a damaged entry
prints its diagnostic collapsed to that one line and the listing
still exits 0. Only a registry that cannot be enumerated at all
exits 1. The user-facing lifecycle, diagnostics and editor
migration steps live in the
[extension user guide](../extensions/README.md).

## 7. Configuration, state and credentials

### 7.1 Files and paths

All resolution goes through `gev_ai::paths` — one home chain for
every config file. Under the gev config directory
(`<home>/.config/gev/` on Linux; the platform equivalent via the
same chain):

| File | Contents | Owner |
|---|---|---|
| `ai.toml` | Provider definitions (`[[providers]]`), top-level `context_policy`, `system_prompt_extra`, `log_dir`, and the `[gevcard]` storage policy | user / `gev model` / editor panel, via `manage` + `spanwrite` + `persist` |
| `state.toml` | Viewer keys + AI slice (below) | two owners, one machinery |
| `theme.toml` | The editor's Custom theme slot | editor |
| `gevcard.toml` | The file credential store (when the file backend is selected) | gevcard |

### 7.2 One `state.toml`, two owners

`state.toml` has exactly two logical owners, and the split is
enforced by the op types each owner can issue:

- **Viewer keys** — `preset`, `compact`, `comments` — owned by the
  editor's state module (`tui/src/state.rs`).
- **AI keys** — `ai_provider` (active pick), `ai_models`
  (per-provider model overrides), `ai_providers` (fallback provider
  definitions that could not be appended to `ai.toml`),
  `ai_blocked` (removal blocks: name + reason) — owned by
  `gev_ai::aistate::AiSlice`.

Both write through the **one** shared transaction machinery in
`gev_ai::statefile` (with `persist`'s locking): same sidecar lock,
same atomic commit, same corruption recovery, same unknown-field
preservation — each owner treats the other's keys as unknowns and
carries them through rewrites verbatim, so a write through one owner
cannot touch the other's fields. Only *names* live in state —
provider names, model ids, env var **names**, credential ids — never
a key value.

### 7.3 Credentials — gevcard

Stored credentials live behind the `CredentialStore` contract in
`client.rs` (envelope get / verified put / logical delete, with a
store-integrity failure class distinct from absence). A
`CredentialEnvelope` binds a secret to its endpoint **origin**:
resolution checks the envelope's origin against the provider's
endpoint via the one shared parser, `client::endpoint_origin`
(→ `EndpointOrigin`, with loopback detection). An origin mismatch,
a store failure, a rejected key and an absent credential are
**distinct refusal classes** (`Refusal::{StoreUnavailable,
CredentialAbsent, StoreDenied, StoreCancelled, InsecureDestination,
…}`) — a send never goes out keyless and never borrows another
method. Two transport rules follow from stored auth: a remote
`http://` endpoint is `InsecureDestination` (loopback is allowed),
and stored-auth requests run with `max_redirects(0)` — a redirect
surfaces as an error rather than carrying the key elsewhere.

Backends, selected by the `[gevcard]` policy in `ai.toml`
(`gevcard/policy.rs`: `StoragePolicy`, `GevcardPolicy`,
`installed_store`):

- **Keyring** — the OS store via `keyring` 4.2.0 / `keyring-core`
  1.1.0 (Windows Credential Manager, macOS Keychain, Linux Secret
  Service). Windows note: the Credential Manager blob limit is
  **2,560 bytes** (`WINDOWS_CREDENTIAL_BLOB_LIMIT` in
  `gevcard/keyring.rs`); an oversized envelope is a *size-limit*
  condition, reported as such — not corruption.
- **File** — `gevcard.toml` on the `persist` transaction machinery,
  with Unix mode enforcement and, on Windows, ACL
  enforcement/verification (`gevcard/winacl.rs`). Selecting the
  plaintext file backend requires **explicit consent as a required
  API parameter** (`PlaintextConsent::Approved` in
  `setup_store_credential` / `setup_stored_provider`): it is never
  inferred from a config value, and an unrecognised storage policy
  is an explicit error, never a silent downgrade.

Stored auth is the ordinary default. Credential ids are generated
internally by `manage::generate_credential_id`: the provider-name
slug + `-main`, collision-suffixed (`-main-2`, …) — e.g. the shipped
default's `openrouter-main`. Env and None auth remain alternatives;
there is no silent migration between methods. The credential prompt
in both hosts is provider-driven: only an *absent* credential
prompts; an env-missing provider *offers* (never forces) conversion
to Stored; a None provider never prompts. There is **no reset
option**: a true clean slate also requires deleting the `gevcard`
entries in the OS credential store.

### 7.4 Logging

`gev_ai::ailog::AiLogger` writes JSONL research logs (prompts,
bodies, responses, usage, fetches) with a redaction set: hosts hand
it the resolved keys *only* so it can scrub them from records.
Logging is OFF unless a log directory is configured
(`ailog::resolve_log_dir`: `GEV_AI_LOG_DIR` beats `ai.toml`'s
`log_dir`). The editor creates the logger at panel open when a
directory is configured and keeps it for the whole session; the CLI
creates one only under `--log` (§6.2).

## 8. Document context in the CLI (A8f snapshot contract)

A document turn (`--file`, or a pipe beside a question) serves **one
snapshot**: the bytes `gev` read once at invocation start. The
snapshot is the turn's whole world — after it is taken, the original
path is never read again, so a file changing on disk mid-turn cannot
leak into the turn.

Mechanics (`cli/src/main.rs`):

- `read_file_bytes` + `snapshot_parts`: one read; NUL bytes or
  invalid UTF-8 are a named failure (exit 1) before any resolution
  or network use. Identity is the **content hash** — FNV-1a 64 over
  the raw bytes, first 6 hex chars (`fnv1a_hex`, a mirror of `rrg`'s
  function; the CLI cannot link `rrg` to share it, so the mirror is
  pinned against values the real binary produced). Lines come from
  `normalize_lines`, likewise mirrored (BOM strip, CRLF/CR → LF) so
  rrg's line ranges and the snapshot's lines are one coordinate
  system.
- For a source file (extension in `KNOWN_EXTENSIONS`), structure
  comes from the **`rrg` subprocess on a snapshot temp file**:
  `write_snapshot_temp` writes the captured bytes to a private temp
  file (original extension preserved; `SnapshotTemp` is a drop guard
  that deletes it), and `run_rrg_outline` makes the contract's one
  invocation — `rrg --json -d 32 <snapshot-path>`, argv array, stdin
  null, stdout captured. The temp file — never the user's live
  file — is what `rrg` reads, so the bytes it outlines are the
  snapshot's *by construction*; the outline is then trusted only if
  its reported hash equals the snapshot hash **and** its
  `total_lines` equals the snapshot's line count.
- `SnapshotDoc` implements `HostDocument` over the snapshot: NEED
  lines/section/find all serve from the snapshot lines and the
  verified section list. Context messages are built by gev-ai's
  shared builders (§5.4) over the snapshot (`SnapshotDoc::context_message`,
  outline text via `render_outline_text`). A piped document has no
  path, extension or structure (`SnapshotDoc::from_piped`, lang
  `text`).

**Degradation** — the three `rrg` failure classes each degrade to
the plain document (whole text, no structure) with a distinctly
worded stderr note; none fails the turn:

| Class | Detection | Note |
|---|---|---|
| `rrg` missing | `locate_rrg()` finds no companion | "rrg was not found beside gev or on PATH…" |
| Execution failure | spawn error or non-zero exit (`RrgOutcome::ExecFailed`) | "rrg could not produce an outline… (it failed to run or exited with an error)" |
| Malformed | unparseable JSON, **or a hash/total-lines mismatch** (`RrgOutcome::Malformed`) | "rrg's outline … could not be understood…" |

(A snapshot-temp write failure is reported with the execution-failure
wording.) Note for maintainers: the doc comment above `SnapshotDoc`
still describes an earlier contract draft ("one re-read + retry on a
mismatch, then a named refusal"); the implemented behaviour is the
table above — a mismatch degrades like malformed output. The comment
is stale; the code governs.

## 9. Editor dispatch and structural discovery

`open` and `new` are built-in bindings to the matching commands of the
registered `gev-editor`. They use the same generic lookup and execution
as `gev ext run`. The editor manifest in `tui/extension.toml` defines
the argv prefixes. The launcher inherits cwd and stdio, waits in the
same process group, and propagates the child's status. Windows uses
`std::process::Command`. Linux and macOS use `posix_spawn` by absolute path.
A missing or broken registration fails before stdin collection or AI
dispatch. A user grant enables ambient environment inheritance for
the registered editor. Direct `gev-editor` remains a standalone entry
point. See the [extension specification](../extensions/A8J.md).

Structural retrieval independently searches for `rrg` beside `gev`
and then through PATH in order. It launches the selected file by
absolute path and keeps the snapshot and plain-document fallback in §8.
The editor itself uses the linked rrg library.

Editor-side grammar (`tui/src/main.rs::parse_args`): `gev-editor
<path>` opens; `gev-editor new <path>` creates — an absent path
starts a create session (the file is created only on first save),
an existing path opens completely normally (`new` never
overwrites), and a bare absent path without `new` is an error.
`--dump` prints the collapsed view as plain text and exits;
`--compact` starts in compact mode; unknown `--` flags are usage
errors (exit 2).

## 10. `gev-editor` — the TUI (`tui/`)

The package is named `gev`, the binary `gev-editor`. The lib
(`tui/src/lib.rs`) splits into the document/outline side
(`outline.rs`, `model.rs`, `rawfile.rs`, `highlight.rs`,
`fallback.rs`, `comments.rs`, `find.rs`, `theme.rs`, `state.rs`,
`textsel.rs`, `clipboard.rs`, `edit.rs`) and the application
(`tui/src/app.rs` + `tui/src/app/`: `ai_panel.rs`, `edit_session.rs`,
`find_bar.rs`, `mouse.rs`, `prefs.rs`, `render.rs`, `terminal.rs`).
The `App`/`Model` in `app.rs` holds the loaded outline, the live
lines, fold state, the edit session and the AI panel state, and is
driven by a crossterm event loop through ratatui rendering.

### 10.1 Structure view

The default view is `rrg`'s folded outline, rendered from the lib's
section tree (`outline::Loaded`, `model::build_tree`) — the same
production the CLI prints, so the collapsed view matches `rrg`'s
output. Properties:

- **Truthful root**: lines belonging to no top-level section are
  shown as root rows; the compact toggle (`c` key, `--compact` at
  launch) omits them. A no-gap root *is* compact — there is no
  fabricated root section.
- **Combined nesting**: a section's container path comes first, then
  indent within the container.
- **Themes**: presets cycled live with `t`, plus a Custom slot read
  from `theme.toml` (`tui/src/theme.rs`). The effective
  `(preset, compact, comments)` triple is persisted to `state.toml`
  as it changes (§7.2).
- Highlighting is hand-rolled on the tree-sitter core Query API
  (`highlight.rs`) for grammar languages; `fallback.rs` provides
  syntect highlighting (vendored syntaxes, no bundled themes) for
  the profile-only languages.
- Mouse: click to select/fold, rendered-text selection
  (`textsel.rs`) with OSC 52 copy (editor-side clipboard:
  `tui/src/clipboard.rs`).

### 10.2 Comments view

`m` toggles `ViewKind::Comments`: a second outline built from the
comment structure instead of the physical structure
(`comments::build` over `rrg::extract`'s `CommentExtraction` —
Module B candidates grouped into a display tree in
`tui/src/comments.rs`). It **refuses with a notice when the file has
fewer than 3 candidate sections**, unless forced. The two views keep
separate fold state and separate display trees; the comments view is
view-only in v1 (no section editing, and A8i proposals are discarded
there — §10.5).

### 10.3 Find

`/` opens the find view over the outline (`find.rs::find_all`,
`SearchState`); in the section editor, Ctrl+F searches **the edited
section only** (`app/find_bar.rs`, the edit-scope search state).

### 10.4 The section editor and undo

Enter on a section opens an edit session (`app/edit_session.rs`):
`make_edit_state` builds an `EditState` buffer (`tui/src/edit.rs`)
over exactly that section's range, and `enter_edit` resolves the
**chain head** — for a wrapper chain (e.g. a Markdown heading chain)
the buffer covers the *displayed* head section's range, not the
chain target's; `save_edit` re-enters the same head after saving.

- **Endings are Policy B**: each buffer line keeps its own original
  line ending (`BufLine.ending`); reconstruction (`rawfile.rs`:
  `RawFile::splice` / `reconstruct`) splices the buffer back into
  the file's raw lines, so untouched parts of the file are
  byte-preserved.
- **Ctrl+S is save-and-stay, hash-guarded**: `save_edit` re-reads
  the file and compares `rrg::rules::fnv1a_hex` of the disk bytes
  against the loaded hash; a mismatch refuses the write and offers
  reload-and-discard (`Pending::Reload`) — nothing is ever
  force-written over an external change. A successful save
  re-parses, rebuilds the outline, and re-enters the same section on
  a fresh buffer.
- **Esc discards**, with a confirmation when the buffer is dirty.
  Enter alone never commits anything.
- **Create sessions** (`gev-editor new <path>` on an absent path):
  the buffer opens empty on a not-yet-existing file; the first
  Ctrl+S is the file's creation (`save_create`).

**Undo** (`edit.rs`): snapshot-based, scoped to section-editor edit
sessions. `EditState` keeps undo/redo stacks of buffer snapshots
(`UNDO_DEPTH = 100`), with coalescing by mutation kind
(`UndoKind`: typing runs and deletion runs coalesce; structural ops
and explicit groups — `begin_undo_group`/`end_undo_group`, e.g. a
paste — never coalesce). Keys: **Ctrl+Z** undo, **Ctrl+Shift+Z** and
**Ctrl+Y** redo. Undo **crosses the save boundary**: after a save,
the new buffer absorbs the old session's history
(`EditState::absorb_history` in `save_edit`), and undoing past the
save point persists the restoration through the same hash-guarded
write path — an external change at that moment refuses and offers
reload, exactly as a save does. A never-saved (create) session never
writes on undo.

### 10.5 The AI panel and A8i selection editing

`a` opens the AI panel (`app/ai_panel.rs`, ~40% bottom panel);
`a` or a right-click with an outline selection asks about the
selection. The panel is a host of the gev-ai `Session` (§5.2): it
installs the resolved config, attaches the credential store and (when
configured) the logger, assembles each send's messages from its
context gatherers (`ai_pending_messages`, target via `ai_target` /
`selection_target`), and applies `Session::poll` outcomes to the
transcript. Panel features: streaming answers with the NEED loop
behind them; a muted usage line (plus cost when the provider
reports it); model/provider dropdown on **Ctrl+P** (capabilities via
the shared `capability_annotation`, §5.6); an add-provider form
whose key field takes the **env var NAME only** under Env auth (a
key value is never typed into the form); rendered-text selection in
the panel with OSC 52 copy. The conversation is per-file and
in-memory only.

**Panel target follows the selection**: while the panel is open,
changing the outline selection retargets the panel
(`ai_follow_selection`) — a different selection starts the
conversation on the new target per the rules in `open_ai_panel`.
Clicking a section's title text selects the whole section; clicking
the gutter still fold-toggles (`app/mouse.rs`).

**A8i — selection-based AI editing (modeless, as built at this
tip).** There is no edit mode and no special key. The flow:

1. The user selects lines in the outline — by dragging, or by
   title-text click (whole section) — and asks in the panel as
   usual. If a selection target exists, `ai_send` appends one quiet
   protocol note to the send (`EDIT_PROTOCOL_NOTE` in
   `ai_panel.rs`): *if* the user asks for a rewrite, the model
   should reply with the complete replacement for the whole
   selection as exactly one fenced code block and nothing else.
   That note is the **only** send-side difference from an ordinary
   ask.
2. Before anything is assembled or transmitted, `ai_edit_shape_check`
   enforces the write fence: the selection must be **one contiguous
   range inside one section's editable lines** (one block, a
   resolving container section, range within the section's
   `edit_range`). Any other shape refuses the send by name, with
   nothing transmitted. Reading is not fenced: the context message
   and NEED fetches may use the wider document.
3. On completion, `ai_note_proposal` runs `extract_proposal` over
   the reply: strip think blocks, count complete fenced blocks.
   **Exactly one** complete block with non-whitespace content is a
   proposal — regardless of prose around it (only the block's own
   lines can ever land, so surrounding prose is harmless). Zero
   blocks, or two or more, extract to nothing, silently; an
   unclosed fence (`CutOff`) and an all-whitespace block
   (`EmptyBlock`) extract to nothing but are **named** in the panel.
4. **Auto-land**: a clean proposal lands in the edit buffer by
   itself on reply completion (`ai_apply_draft`) — *unless the user
   is already typing a follow-up* in the panel input, in which case
   the proposal stays pending behind an Enter-to-apply offer
   ("draft ready — Enter to review it in the editor · Esc discards
   the proposal"). Esc on a pending proposal discards it.
5. The landing re-validates before it splices: the proposal's
   recorded source for the range must still equal the live lines,
   and the range must still sit inside its section's editable lines;
   a mismatch (or a proposal identical to the selected lines)
   drafts nothing, with a notice. The splice itself is
   `EditState::replace_lines` over exactly the selected range,
   inside a session built by the same `make_edit_state` as a
   hand-opened one. **The model never writes the file**: the draft
   is an ordinary dirty edit buffer — Ctrl+S keeps it (hash guard
   and all), Esc discards it (nothing was ever written), Ctrl+Z
   reverses it, including after a save (§10.4).
6. **Span warning**: after landing, `proposal_overlaps_neighbours`
   checks whether the block looks wider than the selection — its
   head or tail aligned-overlapping the file lines immediately
   outside the range with a run of ≥2 consecutive non-trivial lines
   (blank lines and closing-punctuation-only lines are trivial and
   never carry the warning). If so, the draft's status line says the
   reply looks wider than the selection and to check for duplicated
   lines. The check is advisory only; it never blocks or alters a
   landing.

Multi-site edits are out of scope by construction: one selection,
one range, one approval per proposal; a model may at most flag
out-of-range consequences in its prose — it cannot land them.

**Not implemented at this tip**: blank-file generation — `gev new`
on a not-yet-existing file with a whole-empty-buffer AI target
(slice A8i.1b) is approved but **not built**. A create session today
is a plain empty edit buffer (§10.4); the panel has no whole-buffer
generation target for it.

## 11. Cross-platform verification

- **CI** (`.github/workflows/test.yml`) runs the full suite on
  **ubuntu-latest, windows-latest, macos-15 (Apple Silicon) and
  macos-15-intel** on every push and pull
  request: `cargo test --all` independently in each of the four
  package directories, plus the two dependency-boundary checks of
  §2. A second job builds the release binaries on the same four
  platforms and runs the extension lifecycle verification scripts
  (see `scripts/README.md`). The matrix exists because the Windows round caught defects
  Linux never showed (a recursive-`Section`-drop stack overflow,
  Unix-only path assertions, CRLF golden mismatches). Windows
  runners need the MSVC C++ build tools for the tree-sitter
  grammars.
- **Test discipline**: HTTP test fixtures use **blocking** sockets
  (listener/accept/reads) — on Windows an accepted socket inherits
  a non-blocking listener's mode and a non-blocking fixture silently
  drops requests; dropped fixture connections are counted and
  asserted, never swallowed. Windows target checks run with
  `--tests`/`--all-targets`. gevcard's backends share one
  backend-independent contract suite (`gevcard.rs`), run against
  both the file and keyring backends and a mock store.
- **PTY smoke harness**: `pty_ai_smoke.py` in
  `~/workspace/rrg-tui-screenshots/` — **external to this repo** —
  drives the real binaries under a pseudo-terminal for hands-on
  verification of TUI/CLI interaction (panel flows, masked key
  entry, the `gev model` picker) that unit tests cannot reach.
- Platform-specific behaviour is called out where it lives:
  credential blob limit and clipboard confirmation (Windows),
  parent-process shell detection (Windows ToolHelp / Linux `/proc` /
  macOS env-only), OSC 52 semantics (Linux/macOS), state/config
  path resolution (`paths.rs`).

## 12. Invariants a change must not break

1. `gev` and `gev-ai` never depend on `rrg`, the editor, ratatui,
   syntect or tree-sitter (CI-checked on the resolved closure).
2. A rejected or blocked selected provider **blocks** — no silent
   substitution, in resolution, in `Session::send`, and in the
   freshness gate.
3. The freshness gate runs at the true dispatch boundary in both
   hosts; a difference refuses before transmission and is named.
4. Stored credentials never leave under a mismatched origin, over
   remote HTTP, or through a redirect.
5. Plaintext credential storage only with explicit consent passed
   as a required parameter.
6. The CLI's stdout is the final answer only; everything else is
   stderr. `gev -c` output is never executed.
7. A document turn serves one snapshot; structure comes only from
   `rrg` run on that snapshot, hash- and line-count-verified.
8. The model never writes files: AI-proposed text lands only in an
   edit buffer, over exactly the selected range, and reaches disk
   only through the user's Ctrl+S under the hash guard.
9. One `state.toml`, two owners, one transaction machinery; state
   holds names and references, never key values.
10. Dependencies are pinned exactly; new dependencies are a
    deliberate, measured decision (see `docs/archive/early-development/DECISION.md`).
