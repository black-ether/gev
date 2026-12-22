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
                    grammar, bounded collector (exec/collector.rs); tests in
                    exec/tests.rs
ai/src/exec/custody.rs  shared bounded custody registry: one ownership
                    charge per dispatch, recovery, abandonment, shutdown;
                    grouped tests in custody/tests/{support,lifecycle,panics,deposits}.rs
ai/src/exec/unix.rs, unix_shell.rs  Unix process-group supervision and
                    the Unix ShellExecutor (Unix targets only); Unix tests
                    in unix/tests.rs
ai/src/exec/windows.rs  Windows module root: process/job supervision,
                    overlapped reader (reader.rs), combined settlement
                    (combined.rs), anchored ownership registry, acquisition
                    and native wrappers (Windows targets only, crate-private)
ai/src/exec/windows/{handle,lease,registry,acquisition}.rs
                    handle ownership/close state and settlement handles;
                    WindowsLease, backend cleanup, job setup and prelaunch
                    state; process-lifetime registry anchor; pre-creation
                    ownership guards and PublishedProcess emergency cleanup
ai/src/exec/windows/{native,spec,supervision}.rs
                    raw Win32 wrappers; process specification and pre-spawn
                    validation; supervision ordering, terminal cause,
                    execution and cleanup proofs
ai/src/exec/windows/resources.rs
                    private exact system-commit measurement, checked page
                    arithmetic, fixed internal policy sizing using the
                    approved initial defaults and pre-spawn admission
                    (per-job OS limits remain separate)
ai/src/exec/windows/transport.rs  Windows transport module root: shell
                    resolution, prepared-request transport and the concrete
                    WindowsShellExecutor facade (crate-visible as
                    exec::windows::transport; publicly re-exported on
                    Windows as exec::windows_shell and
                    exec::WindowsShellExecutor)
ai/src/exec/windows/transport/{resolution,encoding,executor}.rs
                    shell selection and Git Bash/PowerShell verification;
                    prepared environment, UTF-16 command-line/environment
                    encoding and spec preparation; WindowsShellExecutor,
                    progress mailbox and execution dispatch
ai/src/exec/windows/test_seams.rs, test_fixture_support.rs
                    #[cfg(test)] deterministic seams and worker-thread
                    accounting; Windows test groups in windows/tests/
                    (mod, support, ownership, prelaunch, supervision,
                    emergency, joint, registered, stability, transport),
                    transport/tests.rs and reader/tests.rs
ai/src/profile.rs   named configuration profiles and capabilities
ai/src/manage.rs    provider definition management over ai.toml
ai/src/gevcard.rs   credential store (file / keyring backends)
ai/src/persist.rs   locked atomic persistence (+ statefile.rs, aistate.rs)
ai/src/paths.rs     the one config-root resolution chain
ai/src/ailog.rs     research logging (off unless enabled)
```

Private child modules under `windows/` and `windows/transport/` are internal
navigation boundaries, not public surfaces; the module roots preserve the
existing crate-visible and re-export paths. Test-only modules are
`#[cfg(test)]`; the custody, Unix and exec-root contract production bodies
remain in their single files.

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
  custody, not yet host-enabled.** The SE2-H host-safety
  implementation has independent H-E3 acceptance (evaluated at
  `8142087`) but does not enable a host. Session owns approval
  and mints the dispatch identity; it holds at most one
  `ShellExecutor`, absent by default, and the profile `shell`
  capability defaults off. Platform backends (Unix process
  groups; Windows job objects with an overlapped reader)
  supervise under one custody model in `ai/src/exec/custody.rs`:
  capacity is reserved before native acquisition, one charge
  follows each dispatch through recovery, retention and
  abandonment, exceptional retained owners are separately
  accounted for, and retained ownership stays visible until safe
  disposal. Unix supplies its process-group supervisor and
  `ShellExecutor` (`unix.rs`, `unix_shell.rs`); Windows supplies
  process/job supervision, the overlapped reader, combined
  settlement and a concrete `WindowsShellExecutor` facade over
  shell resolution and transport (`windows.rs` with private
  `handle`, `lease`, `registry`, `acquisition`, `native`,
  `resources`, `spec` and `supervision` modules;
  `windows/transport.rs` with private `resolution`, `encoding`
  and `executor` modules; crate-visible as `exec::windows`,
  publicly re-exported on Windows as `exec::windows_shell` and
  `exec::WindowsShellExecutor`). The Windows registry is anchored
  for the process lifetime — recreating a facade cannot reset the
  budget, and its shutdown is a process-exit operation, never
  per-session teardown. Windows dispatch measures exact system
  commit once before custody reservation and process creation,
  fails closed without a custody charge when measurement or
  admission is unusable, and sizes one fixed internal policy
  value using the owner-approved initial defaults (no profile or
  configuration surface): active-process 256, 1 GiB
  available-commit floor, 50% job-commit ceiling, 16 GiB cap,
  no lower clamp. The exact sized active-process and aggregate
  job-commit limits are computed from that snapshot and submitted
  to the private Job Object before process creation, assignment
  and resume, beside `KILL_ON_JOB_CLOSE`; `JobMemoryLimit`
  readback/enforcement is page-granular, so the effective limit
  rounds an odd-page submitted byte value down to the measured
  page size while the sized submission remains exact.
  Installation failure fails closed through the existing
  no-process cleanup/custody path, and retained leases keep their
  configured limits until disposal. Measured headroom is advisory
  rather than reserved capacity; custody capacity remains an
  ownership bound, not total system-resource consumption; the job
  ceiling is per execution and does not reserve or sum across
  jobs. The process limit is enforced by native process creation,
  not as an absolute total-membership guarantee: system-created
  infrastructure can push observed membership above the limit,
  while all associated processes remain subject to job accounting,
  termination, settlement and custody. Hidden-console
  infrastructure therefore remains a normal job member with no
  exemption. Future user-configurable resource policies remain
  deferred. Unix initial host integration has accepted resource
  limitations: no equivalent process-count limits, memory limits
  or resource admission checks on Linux/macOS, and no claim of
  Windows-equivalent containment; existing lifecycle,
  cancellation, timeout, descriptor isolation and custody
  guarantees remain in force, and Unix resource protection
  (including monitor-and-kill) is deferred to research without a
  commitment. The macOS descriptor proof depends on XNU
  allocated-slot (`fd_nfiles`) semantics; tables above 65,536
  slots, hosts unable to spare two transient pipe descriptors, or
  a signal interrupting the child's single bound read fail closed
  and may refuse execution. Test-support fault hooks remain
  process-global atomics isolated by the feature gate and
  production compile check. Deferred compatibility testing covers
  physical Ctrl+Break keyboard routing and separate Windows
  Console Host versus Windows Terminal as default terminal;
  generated Ctrl+Break API evidence does not establish either.
  No host attaches an executor yet. Production host enablement
  requires host lifecycle integration, host-wide
  reverse-inheritance protection on Windows, and the SE3
  obligations below. Embedded executor shutdown remains
  process-terminal.
- **SE3 host enablement remains separate work.** Before any host
  attaches an executor, SE3 must enforce one live execution across
  the embedded host including unresolved and retained custody
  (including rows hidden from `outstanding()` and evicted
  reports), with admission exclusion atomic with reservation
  rather than snapshot-then-reserve; future concurrent hosts need
  aggregate policy across jobs. Host wiring must retain the
  concrete executor for `resources()`, call bounded executor
  shutdown explicitly on every relevant process exit path without
  per-session Windows shutdown or automatic abandonment, surface
  unresolved custody with exit code 3 taking precedence over
  answer outcomes, bound report size while accounting for blocking
  stderr/log I/O, and test `Drained` and `Outstanding` separately.
  Before attachment, recheck and cover every first-party and
  dependency launch path (including prompt/resize `tput`,
  credential keyring `unixexec` and approval sites) with the
  required gate or restricted Windows launch. Deferred launch work
  remains for daemon self-start forward descriptor exclusion,
  macOS spawn-gate participation including `ps`, Windows detached
  launch safety, the separate concurrent daemon log-open refusal
  investigation, editor Git's own host gate, and general Unix
  extension forward hardening. SE3 also preserves SE1-F acceptance
  and capability freshness (pinned prepared request, cwd and
  executable recheck, one-shot interactive approval, noninteractive
  refusal, Ctrl+C bridging, daemon refusal and generation-only
  `gev -c`) and completes SE0 A7–A11 execution-start, execution-end
  and attempt recording, redaction, the 8 MiB spill bound or
  compliant omission, aggregate quotas, disk and slow-sink
  degradation, platform tests and real-provider smoke. Artifact
  quotas, spill limits and disk-failure degradation remain
  distinct from H4 commit admission.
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
