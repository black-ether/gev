# Repo map — gev

Map at `2ade1d9` (2026-12-12, `cli-daemon-g1`, the accepted
CLI daemon G1 tree). This is the canonical map: it replaces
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
one-shot sessions through its shared session driver (G4),
in-process when embedded or in the resident daemon (G5)
when asked; the editor drives its session in-process from
the AI panel (E1, via E7). `rrg` is independent of the AI
side: the editor links its library; `gev` never links it,
only running its binary over a snapshot of a `--file`
argument to pick what to send the model (plain text
without it). `gev` also manages the set: it reaches the
editor through the extension registry, and its updater
installs, updates and rolls back the components as one.
`gev-ai` and `rrg` depend on nothing in this repo;
everything else points at them.

## The map

Node ids are grouped by component, not numbered in one
sequence: **G** = gev, **A** = gev-ai, **E** = gev-editor,
**R** = rrg, **S** = repo support. Within a group the
numbers run in order; a new node takes its group's next
free number.

```text
G    cli/                              package gev-cli → `gev` binary
G1   cli/src/main.rs                   routing; ask; -c command generation
                                       (shell detection); `gev model`;
                                       document snapshot + rrg subprocess;
                                       first-run/provider prompts;
                                       --serve-ai and --backend routing
G2   cli/src/extensions.rs             extension registry reads, manifest
         + extensions/install.rs       validation, dispatch; transactional
                                       registry install/remove
G3   cli/src/update/                   managed install / update / rollback:
         + update.rs                   release transport + archive/seal
                                       verification; journaled transaction
                                       (transaction/)
G4   cli/src/session_driver.rs         shared one-shot session driver:
                                       runs a gev-ai Session (A3) and
                                       supplies the CLI's answer and
                                       diagnostic handling; used directly
                                       by embedded calls and by the
                                       daemon host (G5)
G5   cli/src/daemon.rs                 AI daemon: `gev --serve-ai` host and
         + daemon/                     the `gev --backend daemon` client;
                                       transports the initial message, the
                                       document snapshot and ordered
                                       session events over native IPC
                                       (daemon/windows.rs named pipes,
                                       daemon/unix.rs Unix domain
                                       sockets); one keyless invocation
                                       at a time, fresh session per
                                       connection
     → depends on: A (ai/) only, plus crossterm and small utilities
     → subprocess: R's `rrg` binary (snapshot outline, G1);
       the registered `gev-editor` extension (open/new, via G2);
       any registered extension (ext run / first-arg alias dispatch)
     → also routed in G1: --update, --rollback, --recover,
       --managed-install (all G3); `gev-recover` is a byte copy of
       `gev` provisioned beside it, not a separate build

A    ai/                               package gev-ai, library only,
                                       strictly internal (no binary,
                                       no user-facing surface)
A1   ai/src/client.rs                  provider config (ai.toml parsing,
                                       resolution, presets), transport,
                                       model discovery,
                                       endpoint_origin, freshness_change
A2   ai/src/manage.rs                  provider definition management
         + spanwrite.rs                (add/edit/remove/rename over
                                       ai.toml and state homes; span
                                       writer underneath)
A3   ai/src/session.rs                 conversation session + NEED loop
         + context.rs                  context policies (full/folded/view)
         + retrieval.rs                NEED fetch against the host's
                                       HostDocument (plain data only)
A4   ai/src/gevcard.rs                 credential store: file backend,
         + gevcard/                    keyring backend, [gevcard] policy,
                                       Windows ACL (winacl.rs)
A5   ai/src/persist.rs                 locked atomic read-modify-write —
         + statefile.rs                the one transaction machinery;
         + aistate.rs                  AI slice of state.toml
         + paths.rs                    the one config-root chain:
                                       GEV_CONFIG_DIR, else ~/.config/gev
A6   ai/src/ailog.rs                   research logging (off unless on)
     → depends on: nothing in this repo

E    tui/                              package `gev` → `gev-editor`
                                       binary (lib + bin)
E1   tui/src/app/ai_panel.rs           editor AI panel: transcript,
                                       provider switcher, add-provider
                                       form/presets, span-write proposals
E2   tui/src/app.rs                    app state / event loop (inline
         + app/ (rest)                 rendering, no alternate screen);
                                       wheel routed by the drawn pane
                                       bounds; scrollbars and keyboard
                                       paging for both panes
E3   tui/src/model.rs                  outline view model over R's
         + outline.rs                  Section tree (via R's published
         + comments.rs                 pipeline); cursor (focus) kept
                                       distinct from explicit selection;
                                       comments view over R's extract/ (R3)
E4   tui/src/edit.rs                   section edit buffer (per-line
         + rawfile.rs                  endings, undo, hash-guarded save);
                                       view-mode deletion staged through
                                       this buffer; raw bytes captured
                                       at open
E5   tui/src/state.rs                  viewer slice of state.toml (via
         + theme.rs                    A5 machinery); theme.toml
E6   tui/src/highlight.rs              tree-sitter highlighting;
         + fallback.rs                 syntect fallback for grammar-less
         + tui/syntaxes/               languages
E7   tui/src/ai.rs                     editor's shim over A: re-exports
                                       plus outline builders that speak
                                       R's Section tree
     → depends on: R (rrg lib) and A (ai/) — the only package
       linking both

R    ./ (repo root)                    package rrg, lib + `rrg` binary
R1   src/tier1.rs                      tier 1: tree-sitter outlines
         + tier2.rs                    tier 2: TOML-profile outlines
         + tier3.rs                    tier 3: generic fallback
         → all produce the one Section tree in src/model.rs
R2   src/cli.rs                        rrg CLI: default outline, plus
                                       `line` and `find` only (no `get`)
         + output.rs                   text/JSON rendering
         + tree.rs                     --tree rendering
R3   src/extract/                      comment extraction (comments.rs)
                                       + comment statistics (stats.rs)
R4   profiles/                         tier-2 language profiles (TOML,
                                       embedded by root build.rs)
R5   src/detect.rs                     language detection
         + rules.rs                    shared tier rules, FNV-1a hash,
                                       line normalization
         + lines.rs                    line/find display
     → depends on: nothing in this repo

S    repo support (no code ships from here except S2's
     installer scripts, which ride in the gev-core and bundle
     archives)
S1   docs/
S2   scripts/install/                  install.sh / install.ps1 +
                                       smoke tests (stable/dev channels,
                                       component sets)
         scripts/release/              package.py / verify.py: four
                                       archives (bundle, gev-core,
                                       gev-editor, rrg) + SHA256SUMS,
                                       release.toml, THIRD-PARTY-NOTICES
         scripts/ (root + extensions/) extension lifecycle probes and
                                       verification helpers
S3   .github/workflows/                test.yml: four platforms,
                                       per-package tests, CI-enforced
                                       dependency-closure boundaries
                                       (G and A); release.yml: packaging
                                       + packaged-set verification
S4   tests/ (per package, plus         fixtures/ (per-language samples),
     in-source tests)                  fuzz/ (rrg outline target),
                                       bench/, eval/ (rrg research
                                       harnesses, not product code)
S5   scripts/measure-cli-daemon.py     measures the CLI process modes
                                       (embedded, fresh daemon, ready
                                       daemon) against a local
                                       deterministic provider: latency
                                       and working set per workload
```

Name inversion: `cli/` builds `gev`; `tui/` is package `gev` but
builds `gev-editor`. `gev-recover` is not a fourth binary — it is
a provisioned copy of `gev` (see G3). The daemon is not a fourth
binary either — it is a mode of `gev` (see G5).

## Cross-component relationships

- **Dependency direction.** E → R and E → A; G → A. A and R depend
  on nothing in the repo. CI checks the *resolved closure* of G
  and A against the boundary in `AGENTS.md`: neither may contain
  rrg, the editor package, syntect or tree-sitter; A additionally
  excludes the whole ratatui family and crossterm, while G's
  named exceptions are crossterm and, for the future session
  wall, ratatui-core and ratatui-crossterm (the ratatui facade
  and ratatui-widgets stay banned in both).
- **gev ↔ rrg is a subprocess contract, never a link.** For
  `--file`, G1 reads the file once into a snapshot, writes it to a
  private temp file, runs `rrg --json -d 32 <snapshot>` (rrg found
  beside `gev` or on PATH), and trusts the outline only after
  verifying rrg's reported FNV-1a hash and line count against the
  snapshot. The hash and line-normalization rules are *mirrored*
  in G1 because G cannot link R (mirror of `src/rules.rs`, R5).
  Missing/failing/mismatching rrg degrades the turn to a
  plain-text document. NEED fetches then serve from the snapshot
  in-process via A3's `HostDocument`.
- **gev client ↔ gev daemon is an IPC contract inside one
  binary.** `gev --backend daemon` sends the initial message and
  the assembled document snapshot to the resident
  `gev --serve-ai` process (G5) and renders the ordered session
  events it streams back; the daemon runs the same session
  driver (G4) over A3 as an embedded call, so provider requests
  and session logs are produced by the same code in both modes.
  The boundary is deliberately narrow: one keyless provider,
  one invocation at a time, a fresh session per connection,
  and unsupported authentication or a busy slot is rejected
  before dispatch; a client whose resolved provider config
  or proxy environment differs from the daemon's is likewise
  refused before anything is sent. The editor does not use
  this path — it drives A3 in-process (E1 via E7).
- **gev ↔ gev-editor is a registry dispatch, not a sibling call.**
  `gev open`/`gev new` resolve the `gev-editor` registration in
  the extension registry under the config root (G2) and spawn it
  argv-only with an empty environment unless the registration
  carries the inherit-env grant; exit codes propagate. The same
  dispatch serves `gev ext run` and first-argument aliases for
  any registered extension. The editor's own package manifest is
  `tui/extension.toml` (contract 1, commands `open`/`new`).
- **One config root for everything (A5).** `GEV_CONFIG_DIR` when
  set, else `<home>/.config/gev` — resolved only through
  `ai/src/paths.rs`. Under it: `ai.toml` (A1/A2), `state.toml`,
  `theme.toml` (E5), `gevcard.toml` (A4), and the extension
  registry (G2). The keyring backend namespaces its service by
  the resolved root, so separated stable/dev installs stay
  separated in native storage too. A daemon and its clients
  must resolve the same root (G5).
- **One state file, two owners, one machinery.** `state.toml`'s
  AI slice is owned by A5 (`aistate`), its viewer slice by E5;
  both write through A5's `statefile`/`persist` locked
  transactions. State holds names and references, never key
  values.
- **The freshness gate lives in A, is called by both hosts.**
  `freshness_change` (A1) compares the installed provider config
  against a fresh resolution at dispatch; either host (G1,
  E1 via E7) refuses before transmission and names the change
  when they differ. A rejected *selected* provider blocks in
  resolution, in the session (A3), and at this gate — no host
  silently substitutes another provider.
- **Credentials never cross upward.** Only A4 touches credential
  material, behind the `CredentialStore` contract in A1, bound
  to the endpoint origin through the one `endpoint_origin`
  parser (A1). Hosts pass plain data (paths, resolved config,
  documents) into A; model-proposed text reaches disk only in
  the editor, as an unsaved buffer edit over the selected range,
  saved by the user's Ctrl+S under E4's hash guard. The daemon
  boundary carries no credential material at all: G5 accepts
  keyless providers only.
- **Install/update/recovery is one machinery in G3**, shared by
  `gev --update`/`--rollback`, the `--managed-install` front end
  the S2 installers drive, and `gev-recover --recover`. It acts
  only on installs recorded in `gev-install.toml`, is journaled
  under one lock ordering with the extension registry (G2's
  install code is reused for the editor component), and treats
  the component set (core / +editor / +rrg / full) as one atomic
  image. Nothing outside G3 and S2 changes what is installed.
