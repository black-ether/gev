# Installing gev locally (A9.1a)

gev has two installation channels. **Stable** is the normal
installation. **Development** is a parallel installation for
local builds, so testing a fresh build never disturbs the stable
setup. Both are installed from a local build — no GitHub release
is involved.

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

## Build

From the repository root (all packages share `target/release/`):

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path cli/Cargo.toml
cargo build --release --locked --manifest-path tui/Cargo.toml
```

## Install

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
2. registers `gev-editor` through gev's own extension mechanism
   with a single-target `extension.toml` generated for the host
   platform (the repository's `tui/extension.toml` is the
   multi-target source used by release packaging later),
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
dev adds only the launcher directory). Put the stable bin
directory and, if you use it, the dev launcher directory on your
PATH. `--from DIR` / `-From DIR` installs from a different build
directory; `--install-dir DIR` / `-InstallDir DIR` overrides the
channel's binary root.

Non-ASCII and otherwise unusual paths are handled: path values in
`gev-install.toml` are serialized as properly escaped TOML
strings, and the generated launchers quote their paths safely.

## Refreshing a development install

Re-run the installer after rebuilding. It replaces the binaries
and re-registers the editor; configuration, credentials and
extension data (under `<config root>/extension-data/`) are
preserved.

## The managed-installation manifest

`gev-install.toml` records the channel, version, target,
configuration root, the managed files and the editor package.
It is the contract the future A9.2 updater will use to recognise
installations it may update: **only** installations carrying
this manifest are gev-managed. Anything else — a `cargo install`
copy, a manually placed binary — is externally managed and will
never be touched by the updater.

## Smoke tests

`scripts/install/smoke-test.sh` and `scripts/install/smoke-test.ps1`
exercise the installers under a sandboxed home: both channel
installation orders, PATH layout, environment preservation,
refresh preservation and failed-registration behaviour. They run
in CI on all four platforms (the `installer` job).
