# Repo map — gev

A concise architecture and navigation map: where things are, who
owns them, and how they relate. Trust the code over this map.
Update it only when boundaries, responsibilities or relationships
change. Implementation detail lives in source comments, product
behaviour in `docs/`, history and verification in `tasks/`.

## System at a glance

Four standalone Cargo packages (no workspace; one shared target
directory). Three executables, one library:

```text
gev-editor ──links──▶ rrg        (outline engine: lib + binary)
    │                 ▲
    └──links──▶ gev-ai ◀──links── gev
                  (shared AI engine, library only)

gev ──subprocess──▶ rrg binary   (snapshot outline for --file)
gev ──registry dispatch──▶ gev-editor (and other extensions)
gev ──IPC──▶ gev daemon          (a mode of the gev binary itself)
```

| Package | Path | Binary | Depends on (in-repo) |
|---|---|---|---|
| `gev-cli` | `cli/` | `gev` | gev-ai |
| `gev-ai` | `ai/` | — (library) | nothing |
| `gev` | `tui/` | `gev-editor` | rrg, gev-ai |
| `rrg` | repo root | `rrg` | nothing |

Name inversion: `cli/` builds `gev`; `tui/` is package `gev` but
builds `gev-editor`. Neither the daemon nor `gev-recover` is a
separate binary — the daemon is a mode of `gev`, and `gev-recover`
is a provisioned copy of it.

## Packages

### gev — `cli/`

The lightweight AI command line and primary product surface:
one-shot asks, shell-command generation, provider/profile
management, extension dispatch, and install/update of the whole
set. The same binary hosts the optional AI daemon.

```text
cli/src/main.rs            routing and the one-shot commands
cli/src/session_driver.rs  shared one-shot Session driver (embedded + daemon)
cli/src/daemon.rs          daemon host/client + lifecycle (daemon/ = IPC transports)
cli/src/profile_cmd.rs     `gev profile` management commands
cli/src/extensions.rs      extension registry, validation, dispatch
cli/src/update/            managed install / update / rollback (journaled)
```

### gev-ai — `ai/`

The shared AI engine: provider configuration, credentials, the conversation session, the NEED retrieval loop and shell execution. Library only, no user-facing surface. Shared AI semantics live here; hosts own presentation, interaction and lifecycle integration.

```text
ai/src/client.rs    provider config, transport, discovery, freshness gate
ai/src/session.rs   conversation session + NEED loop (+ context.rs, retrieval.rs)
ai/src/exec/mod.rs  shell-execution contract: executor trait, request
                    grammar, bounded collector (exec/collector.rs)
ai/src/exec/custody.rs  shared bounded custody registry: one ownership
                    charge per dispatch, recovery, abandonment, shutdown
ai/src/exec/unix.rs, unix_shell.rs  Unix process-group supervision and
                    the Unix ShellExecutor (Unix targets only)
ai/src/exec/windows.rs  Windows process/job supervision, overlapped
                    reader, combined settlement, anchored ownership
                    registry and acquisition (windows/ modules;
                    Windows targets only, crate-private)
ai/src/exec/windows/transport.rs  Windows shell resolution, prepared
                    request transport and the concrete
                    WindowsShellExecutor facade (crate-visible as
                    exec::windows::transport; publicly re-exported on
                    Windows as exec::windows_shell and
                    exec::WindowsShellExecutor)
ai/src/profile.rs   named configuration profiles and capabilities
ai/src/manage.rs    provider definition management over ai.toml
ai/src/gevcard.rs   credential store (file / keyring backends)
ai/src/persist.rs   locked atomic persistence (+ statefile.rs, aistate.rs)
ai/src/paths.rs     the one config-root resolution chain
ai/src/ailog.rs     research logging (off unless enabled)
```

### gev-editor — `tui/`

The terminal viewer and section editor for rrg outlines, with
the AI panel built in. The only package linking both rrg and
gev-ai.

```text
tui/src/app.rs             app state / event loop (+ app/ modules)
tui/src/app/ai_panel.rs    AI panel: transcript, selectors, settings view
tui/src/commands.rs        UI-independent local slash-command registry
tui/src/keybindings.rs     shared keybinding registry and shortcut reference rows
tui/src/model.rs           outline view model over rrg's Section tree
tui/src/edit.rs            section edit buffer (undo, hash-guarded save)
tui/src/state.rs           viewer slice of state.toml (+ theme.rs)
tui/src/highlight.rs       syntax highlighting (tree-sitter, syntect fallback)
tui/src/ai.rs              editor shim over gev-ai
```

### rrg — repo root

The outline engine: extracts a folded, numbered structural
outline of a source file. Knows nothing about AI.

```text
src/model.rs     the one Section tree every tier produces
src/tier1.rs     tree-sitter outlines
src/tier2.rs     TOML-profile outlines (profiles/, embedded by build.rs)
src/tier3.rs     generic fallback
src/cli.rs       rrg CLI and rendering (+ output.rs, tree.rs)
src/extract/     comment extraction and statistics
src/detect.rs    language detection (+ rules.rs, lines.rs)
```

## Cross-component invariants

- **Dependency direction.** gev-ai and rrg depend on nothing in
  the repo; the CLI depends only on gev-ai; the editor alone
  links rrg + gev-ai. CI checks the resolved dependency closure
  of gev-cli and gev-ai against the boundary in `AGENTS.md`.
  gev-ai's platform supervision uses pinned `libc` (Unix) and
  `windows-sys` (Windows) only.
- **gev ↔ rrg is a subprocess contract, never a link.** For
  `--file`, the CLI snapshots the file, runs the rrg binary, and
  trusts the outline only after verifying its hash and line
  count against the snapshot; any failure degrades the turn to
  plain text. The hash/normalization rules are mirrored in
  `cli/src/main.rs` because the CLI cannot link rrg.
- **The daemon is the executing runtime and sole configuration
  authority.** `gev --backend daemon` sends selection names, the
  question and the document snapshot; the daemon resolves the
  current configuration, rechecks freshness immediately before
  dispatch, and streams ordered session events over native IPC.
  Completion, execution release and closure are distinct:
  `Finished` → `Released` → EOF. Network configuration belongs
  to the executing runtime — a frontend's proxy settings do not
  affect a running daemon. The editor never uses this path.
- **Shell execution is a replaceable executor under shared
  custody, not yet host-enabled.** Session owns approval and
  mints the dispatch identity; it holds at most one
  `ShellExecutor`, absent by default, and the profile `shell`
  capability defaults off. Platform backends (Unix process
  groups; Windows job objects with an overlapped reader)
  supervise under one custody model in `ai/src/exec/custody.rs`:
  capacity is reserved before native acquisition, one charge
  follows each dispatch through recovery, retention and
  abandonment, and retained ownership stays visible until safe
  disposal. Capacity is reserved before native acquisition. Each authorized dispatch carries one ownership charge through recovery, retention and abandonment. Exceptional retained owners are separately accounted for, and retained ownership stays visible until safe disposal. Unix supplies its process-group
  supervisor and `ShellExecutor` (`unix.rs`, `unix_shell.rs`);
  Windows supplies process/job supervision, the overlapped reader,
  combined settlement and a concrete `WindowsShellExecutor` facade
  over completed shell resolution and transport (`windows.rs`,
  `windows/transport.rs`; crate-visible as `exec::windows`,
  publicly re-exported on Windows as `exec::windows_shell` and
  `exec::WindowsShellExecutor`). The Windows registry is anchored
  for the process lifetime — recreating a facade cannot reset the
  budget, and its shutdown is a process-exit operation, never
  per-session teardown. No host attaches an executor yet. Production host enablement requires host-appropriate system-resource protection and lifecycle integration, plus host-wide reverse-inheritance protection on Windows and verification of console-creation behaviour for GUI/console parents. Custody capacity bounds authorized ownership, not total system-resource consumption. Embedded executor shutdown remains process-terminal.
- **gev ↔ gev-editor is a registry dispatch, not a sibling
  call.** `gev open`/`new` resolve the registration under the
  config root and spawn argv-only with a cleared environment,
  unless the registration carries the inherit-env grant; exit
  codes propagate. The same dispatch serves all extensions.
- **One config root for everything**, resolved only through
  `ai/src/paths.rs`: `GEV_CONFIG_DIR`, else `~/.config/gev`.
  Under it: `ai.toml`, `state.toml`, `profiles/`, `theme.toml`,
  `gevcard.toml`, the extension registry, daemon metadata/logs.
  The keyring backend namespaces its service by the resolved
  root, so stable/dev installs stay separated in native storage.
- **One state file, two owners, one machinery.** `state.toml`'s
  AI slice is owned by gev-ai, its viewer slice by the editor;
  both write through gev-ai's locked transaction machinery.
  State holds names and references, never key values.
- **Profiles carry behaviour, never key material.** A named
  profile selects provider/model, prompt, context policy and
  capabilities; provider definitions and credentials stay shared
  in `ai.toml` and the credential store. A retained daemon
  session stays bound to the profile it was created under.
- **Credentials never cross upward.** Only gev-ai's gevcard code
  touches credential material, bound to the endpoint origin.
  Hosts pass plain data into gev-ai; the daemon accepts keyless
  providers only, so no credential material crosses the IPC
  boundary at all.
- **A rejected selected provider blocks** — in resolution, in
  the session, and at the freshness gate. No host silently
  substitutes another provider.
- **Install/update/recovery is one machinery** in
  `cli/src/update/`, acting only on installs recorded in
  `gev-install.toml`. Transactions are journaled, take the
  install lock before the registry lock, and treat the
  component set (core / +editor / +rrg / full) as one atomic
  image.

## Repo support

```text
docs/                  product, architecture and install documentation
scripts/install/       one-command installers (stable/dev channels)
scripts/release/       packaging: bundle, gev-core, gev-editor, rrg archives
scripts/               extension and platform verification helpers
.github/workflows/     test.yml (four platforms, per-package tests,
                       dependency-closure checks); release.yml
tests/, fixtures/,     per-package tests and language samples;
fuzz/, bench/, eval/   rrg research harnesses (not product code)
tasks/current/         active task records
tasks/archive/         completed task and acceptance records
```
