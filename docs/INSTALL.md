# Installing gev

The full installation includes the `gev` AI command, the `gev-editor`
viewer and the `rrg` outline engine described in the [README](../README.md).

gev has two installation channels. **Stable** is the normal
installation. **Development** is a parallel installation for
testing builds in an isolated configuration and extension registry.
Both channels support local builds and prebuilt bundles.

| | Stable | Development |
|---|---|---|
| Invoke as | `gev` | `gev-dev` |
| Binaries | `~/.local/gev/bin` (Linux/macOS), `%LOCALAPPDATA%\gev\bin` (Windows) | `~/.local/gev-dev/libexec`, `%LOCALAPPDATA%\gev-dev\libexec` — **not** a PATH directory |
| PATH entry | the bin directory above | `~/.local/gev-dev/bin` / `%LOCALAPPDATA%\gev-dev\bin`, containing only the `gev-dev` launcher |
| Configuration root | `~/.config/gev` (the default root) | `~/.config/gev-dev`, selected by `GEV_CONFIG_DIR` |
| Extension registry | `<config root>/extensions/` | its own |
| Credentials | keyring service `gevcard`, file store under the default root | keyring service `gevcard-<hash>`, file store under the dev root |

The layout is deliberate: the development binaries live in
`libexec`, off PATH, so **bare `gev` always resolves to the
stable installation**, whichever channel was installed first.
There is no development `gev` executable on PATH.

`gev-dev` is a small generated launcher script (`gev-dev` /
`gev-dev.cmd`), not a second compiled core: it sets
`GEV_CONFIG_DIR` to the development root and runs the development
installation's `gev`. Configuration, extension registry and
credentials stay separate because both the `gev` CLI and
`gev-editor` resolve their configuration root through the same
shared paths chain, which honours `GEV_CONFIG_DIR` first.

Credential isolation does not rely on directories alone: the
native credential store (Windows Credential Manager, macOS
Keychain, Linux Secret Service) is shared per user account, so
the keyring backend derives its service namespace from the
configuration directory — `gevcard` for the default root (so
existing credentials stay reachable) and `gevcard-<hash>` for any
other root. The file credential store (`gevcard.toml`) is per
configuration root by construction.

## Install a prebuilt bundle

Choose the complete `gev-<version>-<target>` archive from the
`gev-release-set` CI artifact or a tagged GitHub Release. Use the
target for your machine:

| Platform | Target | Format |
|---|---|---|
| Windows x64 | `x86_64-pc-windows-msvc` | ZIP |
| Linux x64 | `x86_64-unknown-linux-gnu` | tar.gz |
| Apple Silicon macOS | `aarch64-apple-darwin` | tar.gz |
| Intel macOS | `x86_64-apple-darwin` | tar.gz |

Before extracting, compare the archive's SHA-256 digest with its
line in the accompanying `SHA256SUMS`. Use `Get-FileHash -Algorithm SHA256 <archive>`
on Windows, `sha256sum <archive>` on Linux or `shasum -a 256 <archive>`
on macOS. Extract into a new directory and run the bundled installer
from that directory. On Linux/macOS run `sh ./install.sh`. On
Windows run `.\install.ps1` with PowerShell 5.1 or 7.

The installer takes its channel and target from the package's
`release.toml`. CI development artifacts and tagged prereleases
install into the development layout and are invoked as `gev-dev`.
Stable releases install as `gev`. The bundle installs `gev` and
`rrg` from `bin/` and registers the supplied editor package from
`extensions/gev-editor/`. Re-run the bundled installer to refresh
that channel. Follow the same PATH directions as for local builds.

## Component sets

A managed installation has a component set: `gev` is always
installed; `rrg` and the editor are optional. The bundle installs
the full set. The modular archives are
`gev-core-<version>-<target>`, `gev-editor-<version>-<target>`
and `rrg-<version>-<target>`; the `gev-core` archive carries the
same installer and installs a managed core-only installation —
a first-class path, not a partial one. The core and companion
are in their respective `bin/` directories. Set `GEV_CONFIG_DIR`
to your development root before running a standalone development
core directly. The bundled `gev-dev` launcher sets it for you.

Pass `--components core`, `--components core,rrg`,
`--components core,editor` or `--components core,rrg,editor` to
the installer (`-Components` in PowerShell) to choose the set
explicitly. On an existing installation that is a membership
change, and the two kinds behave differently. A change to the
**binary set** — adding or removing `rrg` — runs as the same
kind of journaled transaction as a refresh, but it is not
rollback-able: a successful binary membership change discards
the retained rollback generation, with a notice printed at the
time, because rollback never undoes a component choice. A
failed one restores the previous state and leaves the retained
generation valid. An **editor-only** change — adding or
removing only the editor, with the binaries and the version
unchanged — preserves the retained generation: the previous
core version remains the rollback target, and the current
editor registration stands across a later rollback. Without
`--components`, a refresh keeps the installed set. An update
never adds or removes a component.

Adding a component over a file the managed installation does
not own is refused, with or without `--take-over`: the
installer names the file's path and leaves it exactly as it
is — it never moves, renames or deletes a file it does not
own. Move the file away yourself, then re-run the installer.
`--take-over` (`-TakeOver` in PowerShell) has one narrow
meaning, covered below: adopting a managed binary that was
replaced outside the installer.

To add `rrg` or the editor from their modular archives, extract
the archive and merge its payload (`bin/rrg`, or the
`extensions/gev-editor/` directory) into an extracted `gev-core`
or bundle directory, then run that directory's installer with
the matching `--components` list. The `rrg` and `gev-editor`
archives carry no installer of their own; their normal consumer
is `gev --update` (below). Registering the modular editor by
hand with `gev ext install <directory> --inherit-env` also
works, but that registers it as your own extension choice,
outside the managed set: the updater will not refresh it.
Match the channel, target and coordinated versions in
`release.toml` to your installation in every case.

## Build locally

From the repository root (all packages share `target/release/`):

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path cli/Cargo.toml
cargo build --release --locked --manifest-path tui/Cargo.toml
```

## Install a local build

Linux / macOS:

```sh
scripts/install/install.sh            # stable
scripts/install/install.sh --dev      # development
```

Windows (PowerShell 5.1 or 7):

```powershell
scripts\install\install.ps1                 # stable
scripts\install\install.ps1 -Channel dev    # development
```

Each install:

1. copies `gev` and `rrg` into the channel's binary directory,
2. registers `gev-editor` on first install through gev's extension mechanism
   with a single-target `extension.toml` generated for the host
   platform (release packaging uses the multi-target source
   `tui/extension.toml`),
3. writes `gev-install.toml` next to the binaries — **only after
   registration succeeds**.

Registration always runs with `GEV_CONFIG_DIR` set explicitly to
the channel's own root, so an ambient value in your shell cannot
redirect it, and the installer restores your previous
`GEV_CONFIG_DIR` (set or unset) when it finishes. If registration
fails, the install aborts: the previous binaries and the previous
editor registration are restored where they existed, and no
manifest is written for the failed state.

On Linux/macOS the script prints the PATH line to add; on Windows
it updates the user PATH itself (stable adds its bin directory,
dev adds only the launcher directory). Use `-NoPath` to manage the
Windows PATH yourself. Put the stable bin
directory and, if you use it, the dev launcher directory on your
PATH. `--from DIR` / `-From DIR` installs from a different build
directory; `--install-dir DIR` / `-InstallDir DIR` overrides the
channel's binary root.

Non-ASCII and otherwise unusual paths are handled: path values in
`gev-install.toml` are serialized as properly escaped TOML
strings, and the generated launchers quote their paths safely.

## Refreshing a development install

Re-run the installer after rebuilding. It refreshes the binaries and
replaces the registered editor when it is the managed package for the
installed version. It preserves configuration, credentials and extension
data under `<config root>/extension-data/`.

## The managed-installation manifest

`gev-install.toml` records the channel, version, target,
configuration root, the managed files and the editor package.
The managed files and the editor package together are the
installation's component set. The updater uses this manifest to
recognize managed installations. A file the manifest does not
list — your own `rrg` beside a core-only install, for example —
is externally managed: updates, membership changes and rollback
never modify or delete it. Continue using Cargo, a package
manager or your manual installation method for copies installed
outside this contract.

A managed file's identity between operations is the retained
record of the last completed transaction. If a managed binary
is replaced outside the installer — copied over by hand, for
example — the next update, refresh or rollback refuses and
names the file. Restore the original, or re-run the installer
with `--take-over` to adopt the replacement as the current
state. The record exists only while a generation is retained:
after a first install, and after a binary membership change
has discarded the retained generation, there is no record,
and a replacement made in that window is **not** detected — it
becomes part of the state the next transaction snapshots.
Detection resumes once a transaction completes and is
retained. (An editor-only change keeps the generation
retained, so detection continues across one.) No other
detection is claimed: a file outside the declared set is
simply not the installation's business.

## Update a managed installation

Run `gev --update` for stable or `gev-dev --update` for development.
The command checks GitHub for a newer release in the installed
channel, downloads and verifies only the components in the
installed set (the per-component archives; releases that ship
only the bundle are applied from the bundle whole), and applies
the result as one journaled transaction — the set changes
completely or not at all, and an update never adds or removes a
component. All selected archives are verified against one
release identity — version, channel, target, and a single
shared revision — before any transaction begins. Installer refreshes use the same
`.gev-update.lock` and registry lock. Refresh and update preserve
an absent editor and retain an existing editor's environment grant.

If an operation was interrupted, run `./gev-recover --recover`
from the installation's binary directory (use
`.\gev-recover.exe --recover` on Windows). That independent
executable is provisioned before the journal is published and
works when the normal binary is absent. It is a byte copy of the
`gev` that started the interrupted operation, and every update,
refresh and rollback first repairs it — if it is missing, damaged
or from an older version — to match the `gev` about to run, so the
helper that survives a failure is always the one that understands
the operation's records. It is never replaced while an interrupted
operation is still waiting for it. For development installs,
the recovery executable is in `gev-dev/libexec` beside `gev`, with
the launcher in `gev-dev/bin`.

The helper recovers interrupted operations only. If `gev` itself
was deleted outside an interrupted operation, the helper reports
that there is nothing to recover — reinstall the bundle to repair
the installation.

`gev --rollback` restores the previous retained generation without
network access. Run `gev-dev --rollback` for the dev installation.
The current generation then becomes the available rollback target.
Rollback works within one binary component set: a binary
membership change discards the retained generation (see
Component sets), so there is nothing to roll back to across
one. An editor-only change does not discard it. Within one
set, rollback restores the retained binaries and the retained
editor version, and preserves the editor's current registration
choice — a registration you removed stays removed — along with
its environment permission, extension data and configuration.

## Smoke tests

`scripts/install/smoke-test.sh` and `scripts/install/smoke-test.ps1`
exercise the installers under a sandboxed home: both channel
installation orders, PATH layout, environment preservation,
refresh preservation, failed-registration behaviour, the
component-set lifecycle (core-only install, same-set rollback,
membership addition and removal with retained-generation
invalidation), the ownership flows (an unmanaged companion is
refused outright and never moved; a replaced managed binary is
adopted only under `--take-over`), and the editor-only
lifecycle (registration changes that preserve the core rollback
target). They run in CI on all four platforms (the `installer` job).
