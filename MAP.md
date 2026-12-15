# Repo map — gev

Map at `d9b024a` (2026-12-12, `cli-daemon-g1`, the accepted
CLI daemon G1 tree). This is the only map file: it replaces
both the original detailed map (formerly `REPOMAP.md`) and
the abbreviated map produced during the CLI daemon G1
close-out. Task acceptance records live in `tasks/archive/`,
engineering rules in `AGENTS.md` and `docs/ENGINEERING.md` —
neither is duplicated here.

## What this repo is

Three executables built from four standalone Cargo packages
(no workspace; one shared target directory, so a release build
drops all three binaries side by side in `target/release/`):

- **`gev`** (`cli/`, package `gev-cli`) — the lightweight AI
  command line and the primary product surface: ask questions,
  generate shell commands, manage providers, manage extensions,
  and install/update the whole set. It links `gev-ai` only.
  The same binary also hosts the optional AI daemon
  (`gev --serve-ai`, reached with `gev --backend daemon`);
  embedded execution remains the default.
- **`gev-ai`** (`ai/`) — the shared AI engine, a library only:
  provider configuration, credentials, the conversation session
  and the retrieval loop. It has no binary and no user-facing
  surface, and depends on nothing else in the repo.
- **`gev-editor`** (`tui/`, package `gev`) — the terminal
  viewer and section editor for rrg outlines, with the AI panel
  built in. It is the only package that links both `rrg` and
  `gev-ai`.
- **`rrg`** (repo root) — the outline engine: a CLI and library
  that extract a folded, numbered structural outline of a source
  file (tree-sitter first, TOML profiles and a generic fallback
  behind it). It knows nothing about AI.

How they relate: `gev` and `gev-editor` are two hosts over
one shared engine, `gev-ai` — all provider, credential,
session and retrieval logic lives there, so their AI
behavior is identical and they share one configuration
root, one state file and one credential store. The two
hosts still drive the engine differently: the CLI runs
one-shot sessions through its shared session driver
(`cli/src/session_driver.rs`), in-process when embedded or
in the resident daemon when asked; the editor drives its
session in-process from the AI panel. `rrg` is independent
of the AI side: the editor links its library; `gev` never
links it, only running its binary over a snapshot of a
`--file` argument to pick what to send the model (plain
text without it). `gev` also manages the set: it reaches
the editor through the extension registry, and its updater
installs, updates and rolls back the components as one.
`gev-ai` and `rrg` depend on nothing in this repo;
everything else points at them.

## The map

### gev — `cli/`, package `gev-cli`, binary `gev`

```text
cli/src/main.rs                   routing; ask; -c command generation
                                  (shell detection); `gev model`;
                                  document snapshot + rrg subprocess;
                                  first-run/provider prompts;
                                  --serve-ai and --backend routing
cli/src/profile_cmd.rs            `gev profile` management: list /
                                  show / create / copy / rm / use —
                                  named configuration profiles (C1)
                                  over ai/src/profile.rs
cli/src/extensions.rs             extension registry reads, manifest
    + extensions/install.rs       validation, dispatch; transactional
                                  registry install/remove
cli/src/update/                   managed install / update / rollback:
    + update.rs                   release transport + archive/seal
                                  verification; journaled transaction
                                  (transaction/)
cli/src/session_driver.rs         shared one-shot session driver:
                                  runs a gev-ai Session and supplies
                                  the CLI's answer and diagnostic
                                  handling; used directly by embedded
                                  calls and by the daemon host
cli/src/daemon.rs                 AI daemon: `gev --serve-ai` host and
    + daemon/                     the `gev --backend daemon` client;
                                  the daemon is the executing runtime
                                  and sole configuration authority: the
                                  client sends selection names, the
                                  question, the document snapshot and
                                  the rendered acquisition outputs, and
                                  the daemon resolves the current
                                  configuration at dispatch, assembles
                                  the first message under its resolved
                                  context policy, and transports ordered
                                  session events over native IPC
                                  (daemon/windows.rs named pipes,
                                  daemon/unix.rs Unix domain sockets),
                                  protocol v8 lifecycle Finished ->
                                  Released -> EOF (completion, execution
                                  release, closure distinct);
                                  one keyless invocation at a time,
                                  fresh session per connection — or a
                                  daemon-retained session when the ask
                                  explicitly selects one (`--session
                                  new|<id>`, `gev --close-session <id>`;
                                  idle-TTL expiry, in-memory only);
                                  the selection may name a C1 profile
                                  (`--profile`), which the daemon
                                  resolves under its own authority,
                                  and a retained session binds the
                                  profile it was created under —
                                  or a daemon-owned detached execution
                                  when the ask selects `--detach`: the
                                  turn survives its consumers, is
                                  reattached or cancelled by turn id
                                  (`gev --attach`, `gev --cancel-turn`)
                                  over a second, never-Busy control
                                  endpoint, and replays its buffered
                                  events from any sequence position;
                                  its turn identity is reserved at
                                  registration (never reused), and a
                                  completed record is collected only
                                  on the consumer's explicit
                                  acknowledgement after `Released`.
                                  Network configuration is the daemon's
                                  own: proxy changes in a frontend shell
                                  do not affect a running daemon.
                                  PG6 adds process lifecycle management
                                  over the same daemon: `gev daemon
                                  start|stop|restart|status|logs`
                                  spawns it detached (Unix setsid,
                                  Windows DETACHED_PROCESS) with
                                  stdout/stderr in the config root's
                                  `daemon.log`, the daemon writes
                                  `daemon.json` metadata (pid, instance
                                  id, config root — a pid alone is
                                  never trusted), and status/shutdown
                                  run over the control endpoint:
                                  status works while an execution is
                                  active, and shutdown refuses while
                                  one is, otherwise discarding
                                  retained state explicitly, by count.
                                  Admission and shutdown are
                                  transitions of one mutex-guarded
                                  lifecycle state (mutually exclusive
                                  by construction); Unix endpoints
                                  are fixed at /tmp/gev-ai-<uid>/
                                  regardless of XDG_RUNTIME_DIR, so
                                  the config root alone keys daemon
                                  ownership; running-checks are
                                  termination-aware (a zombie is not
                                  running) and lifecycle queries
                                  distinguish incompatible and
                                  unresponsive daemons from stopped
```

- Depends on: `gev-ai` (`ai/`) only, plus crossterm and small
  utilities.
- Subprocess: rrg's `rrg` binary (snapshot outline, from
  `main.rs`); the registered `gev-editor` extension (open/new,
  via the extension registry); any registered extension
  (`ext run` / first-arg alias dispatch).
- Also routed in `main.rs`: `--update`, `--rollback`,
  `--recover`, `--managed-install` (all in `update/`);
  `gev-recover` is a byte copy of `gev` provisioned beside it,
  not a separate build.

### gev-ai — `ai/`, package `gev-ai`, library only

Strictly internal: no binary, no user-facing surface.

```text
ai/src/client.rs                  provider config (ai.toml parsing,
                                  resolution, presets), transport
                                  (model execution: reqwest/rustls async
                                  with genuine cancel termination;
                                  discovery: ureq), model discovery,
                                  endpoint_origin, freshness_change
ai/src/manage.rs                  provider definition management
    + spanwrite.rs                (add/edit/remove/rename over
                                  ai.toml and state homes; span
                                  writer underneath)
ai/src/session.rs                 conversation session + NEED loop
                                  (enforces the resolved NEED
                                  capability from the turn snapshot,
                                  C2)
    + context.rs                  context policies (full/folded/view);
                                  system-prompt composition (layer 1
                                  profile instructions vs layer 2
                                  host prompt, C1); the protocol
                                  core's NEED instructions are
                                  omitted when NEED is disabled (C2)
    + retrieval.rs                NEED fetch against the host's
                                  HostDocument (plain data only)
ai/src/gevcard.rs                 credential store: file backend,
    + gevcard/                    keyring backend, [gevcard] policy,
                                  Windows ACL (winacl.rs)
ai/src/persist.rs                 locked atomic read-modify-write —
    + statefile.rs                the one transaction machinery;
    + aistate.rs                  AI slice of state.toml
    + paths.rs                    the one config-root chain:
                                  GEV_CONFIG_DIR, else ~/.config/gev
ai/src/profile.rs                 named configuration profiles (C1):
                                  profiles/<name>.toml schema,
                                  validation, containment, two-regime
                                  resolution (default = legacy; named =
                                  closed), per-frontend assignments,
                                  profile-scoped selection writes;
                                  the [capabilities] section (C2:
                                  typed `Capabilities` in client.rs,
                                  one implemented toggle — `need`)
ai/src/ailog.rs                   research logging (off unless on);
                                  turn_start carries the per-turn
                                  effective-resolution record
                                  (including the effective NEED
                                  capability, C2)
```

- Depends on: nothing in this repo.

### gev-editor — `tui/`, package `gev`, binary `gev-editor`

Lib + bin.

```text
tui/src/app/ai_panel.rs           editor AI panel: transcript,
                                  provider switcher, add-provider
                                  form/presets, span-write proposals;
                                  the inline settings view (C3.2)
                                  is a mode of this panel, its
                                  changes routed through gev-ai's
                                  profile/state operations
tui/src/app.rs                    app state / event loop (inline
    + app/ (rest)                 rendering, no alternate screen);
                                  wheel routed by the drawn pane
                                  bounds; scrollbars and keyboard
                                  paging for both panes
tui/src/model.rs                  outline view model over rrg's
    + outline.rs                  Section tree (via rrg's published
    + comments.rs                 pipeline); cursor (focus) kept
                                  distinct from explicit selection;
                                  comments view over rrg's extract/
tui/src/edit.rs                   section edit buffer (per-line
    + rawfile.rs                  endings, undo, hash-guarded save);
                                  view-mode deletion staged through
                                  this buffer; raw bytes captured
                                  at open
tui/src/state.rs                  viewer slice of state.toml (via
    + theme.rs                    gev-ai's persist machinery);
                                  theme.toml
tui/src/highlight.rs              tree-sitter highlighting;
    + fallback.rs                 syntect fallback for grammar-less
    + tui/syntaxes/               languages
tui/src/ai.rs                     editor's shim over gev-ai:
                                  re-exports plus outline builders
                                  that speak rrg's Section tree
tui/src/commands.rs               UI-independent local
                                  slash-command registry for the
                                  AI chat input: typed ids,
                                  canonical paths + aliases,
                                  deterministic ranked search,
                                  strict exact resolution
                                  (malformed nested paths refuse;
                                  registry name collisions are
                                  validated); the panel owns
                                  rendering, keys and dispatch
```

- Depends on: rrg (lib) and gev-ai — the only package linking
  both.

### rrg — repo root, package and binary `rrg`

Lib + `rrg` binary.

```text
src/tier1.rs                      tier 1: tree-sitter outlines
    + tier2.rs                    tier 2: TOML-profile outlines
    + tier3.rs                    tier 3: generic fallback
                                  → all produce the one Section tree
                                  in src/model.rs
src/cli.rs                        rrg CLI: default outline, plus
    + output.rs                   `line` and `find` only (no `get`);
    + tree.rs                     text/JSON rendering; --tree rendering
src/extract/                      comment extraction (comments.rs)
                                  + comment statistics (stats.rs)
profiles/                         tier-2 language profiles (TOML,
                                  embedded by root build.rs)
src/detect.rs                     language detection
    + rules.rs                    shared tier rules, FNV-1a hash,
                                  line normalization
    + lines.rs                    line/find display
```

- Depends on: nothing in this repo.

### Repo support

No code ships from here except the installer scripts, which
ride in the gev-core and bundle archives.

```text
docs/
scripts/install/                  install.sh / install.ps1 +
                                  smoke tests (stable/dev channels,
                                  component sets)
scripts/release/                  package.py / verify.py: four
                                  archives (bundle, gev-core,
                                  gev-editor, rrg) + SHA256SUMS,
                                  release.toml, THIRD-PARTY-NOTICES
scripts/ (root + extensions/)     extension lifecycle probes and
                                  verification helpers
.github/workflows/                test.yml: four platforms,
                                  per-package tests, CI-enforced
                                  dependency-closure boundaries
                                  (gev-cli and gev-ai); release.yml:
                                  packaging + packaged-set
                                  verification
tests/ (per package, plus         fixtures/ (per-language samples),
in-source tests)                  fuzz/ (rrg outline target),
                                  bench/, eval/ (rrg research
                                  harnesses, not product code)
scripts/measure-cli-daemon.py     measures the CLI process modes
                                  (embedded, fresh daemon, ready
                                  daemon) against a local
                                  deterministic provider: latency
                                  and working set per workload
scripts/verify-pg6-windows.py     native Windows probes for the PG6
                                  daemon lifecycle: capture-pipe
                                  start, named-pipe status and raw
                                  shutdown, duplicates, independence,
                                  terminated-process detection, real
                                  console closure (isolated roots)
```

Name inversion: `cli/` builds `gev`; `tui/` is package `gev` but
builds `gev-editor`. `gev-recover` is not a fourth binary — it is
a provisioned copy of `gev` (see `cli/src/update/`). The daemon
is not a fourth binary either — it is a mode of `gev` (see
`cli/src/daemon.rs`).

## Cross-component relationships

- **Dependency direction.** The editor depends on rrg and
  gev-ai; the CLI depends on gev-ai. gev-ai and rrg depend
  on nothing in the repo. CI checks the *resolved closure* of
  the CLI and gev-ai against the boundary in `AGENTS.md`:
  neither may contain rrg, the editor package, syntect or
  tree-sitter; gev-ai additionally excludes the whole ratatui
  family and crossterm, while the CLI's named exceptions are
  crossterm and, for the future session wall, ratatui-core
  and ratatui-crossterm (the ratatui facade and
  ratatui-widgets stay banned in both).
- **gev ↔ rrg is a subprocess contract, never a link.** For
  `--file`, `cli/src/main.rs` reads the file once into a
  snapshot, writes it to a private temp file, runs
  `rrg --json -d 32 <snapshot>` (rrg found beside `gev` or on
  PATH), and trusts the outline only after verifying rrg's
  reported FNV-1a hash and line count against the snapshot.
  The hash and line-normalization rules are *mirrored* in
  `main.rs` because the CLI cannot link rrg (mirror of
  `src/rules.rs`). Missing/failing/mismatching rrg degrades
  the turn to a plain-text document. NEED fetches then serve
  from the snapshot in-process via gev-ai's `HostDocument`.
- **gev client ↔ gev daemon is an IPC contract inside one
  binary.** `gev --backend daemon` sends the initial message
  and the assembled document snapshot to the resident
  `gev --serve-ai` process (`cli/src/daemon.rs`) and renders
  the ordered session events it streams back; the daemon runs
  the same session driver (`cli/src/session_driver.rs`) over
  gev-ai's Session as an embedded call, so provider requests
  and session logs are produced by the same code in both
  modes. The boundary is deliberately narrow: one keyless
  provider, one invocation at a time, a fresh session per
  connection, and unsupported authentication or a busy slot
  is rejected before dispatch; a client whose resolved
  provider config or proxy environment differs from the
  daemon's is likewise refused before anything is sent. The
  editor does not use this path — it drives the Session
  in-process from its AI panel.
- **gev ↔ gev-editor is a registry dispatch, not a sibling
  call.** `gev open`/`gev new` resolve the `gev-editor`
  registration in the extension registry under the config
  root (`cli/src/extensions.rs`) and spawn it argv-only with
  an empty environment unless the registration carries the
  inherit-env grant; exit codes propagate. The same dispatch
  serves `gev ext run` and first-argument aliases for any
  registered extension. The editor's own package manifest is
  `tui/extension.toml` (contract 1, commands `open`/`new`).
- **One config root for everything.** `GEV_CONFIG_DIR` when
  set, else `<home>/.config/gev` — resolved only through
  `ai/src/paths.rs`. Under it: `ai.toml`, `state.toml`,
  `profiles/<name>.toml` (C1 named configuration profiles:
  behavior only — provider/model selection, prompt,
  context policy — never key material; provider
  definitions and credentials stay shared in `ai.toml`
  and the credential store),
  `theme.toml`, `gevcard.toml`, and the extension registry.
  The keyring backend namespaces its service by the resolved
  root, so separated stable/dev installs stay separated in
  native storage too. A daemon and its clients must resolve
  the same root.
- **One state file, two owners, one machinery.**
  `state.toml`'s AI slice is owned by gev-ai's `aistate`, its
  viewer slice by the editor's `state.rs`; both write through
  gev-ai's `statefile`/`persist` locked transactions. State
  holds names and references, never key values.
- **The freshness gate lives in gev-ai, is called by both
  hosts.** `freshness_change` (in `ai/src/client.rs`) compares
  the installed provider config against a fresh resolution at
  dispatch; either host (the CLI in `main.rs`, the editor in
  its AI panel) refuses before transmission and names the
  change when they differ. A rejected *selected* provider
  blocks in resolution, in the session, and at this gate —
  no host silently substitutes another provider.
- **Credentials never cross upward.** Only gev-ai's gevcard
  code touches credential material, behind the
  `CredentialStore` contract in `ai/src/client.rs`, bound to
  the endpoint origin through the one `endpoint_origin`
  parser. Hosts pass plain data (paths, resolved config,
  documents) into gev-ai; model-proposed text reaches disk
  only in the editor, as an unsaved buffer edit over the
  selected range, saved by the user's Ctrl+S under the edit
  buffer's hash guard. The daemon boundary carries no
  credential material at all: the daemon accepts keyless
  providers only.
- **Install/update/recovery is one machinery** in
  `cli/src/update/`, shared by `gev --update`/`--rollback`,
  the `--managed-install` front end the installer scripts
  drive, and `gev-recover --recover`. It acts only on
  installs recorded in `gev-install.toml`, is journaled under
  one lock ordering with the extension registry (the
  registry's install code is reused for the editor
  component), and treats the component set (core / +editor /
  +rrg / full) as one atomic image. Nothing outside
  `cli/src/update/` and `scripts/install/` changes what is
  installed.
