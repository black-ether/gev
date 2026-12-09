# Scripts

## Installation (A9.1a)

- `install/install.sh` (Linux/macOS) and `install/install.ps1`
  (Windows) install a locally built gev set into the stable or
  development channel directory, write `gev-install.toml`, and
  register the editor through the extension mechanism. See
  `docs/INSTALL.md`.
- `install/smoke-test.sh` and `install/smoke-test.ps1` exercise
  the installers under a sandboxed home (both channel orders,
  refresh, environment preservation, failed registration with
  rollback) and run natively in CI's `installer` job.

## Verification scripts

Cross-platform:

- `extensions/a8j3d_verify.py` runs on Windows, Linux and macOS with
  Python 3 and a `rustc` on PATH. It compiles
  `extensions/probe.rs` — a standalone extension built with a bare
  `rustc` (no Cargo project, no gev code) — and drives the full
  public extension lifecycle of one unchanged release `gev` binary
  under an isolated home: install, list, run, alias, environment
  policy, persistent data, removal and reinstall, then AI-core and
  standalone `rrg` checks. With `--editor` and `--editor-manifest`
  it also exercises the official editor migration in a second
  isolated home. This is the A8j.3d independent acceptance driver,
  reused as the A8j.4c integrated lifecycle gate on every supported
  platform.
- `extensions/probe.rs` is the fixture extension for
  `a8j3d_verify.py`; it is not built by Cargo and is not part of any
  package.

macOS only:

- `probe-extension-macos.py` runs on native macOS with Python 3 and Xcode command-line tools. It checks Darwin filesystem and process behavior for extension installation and launch using temporary fixtures.
- `verify-extension-editor-macos.py` runs on native macOS with Python 3.11+ and freshly built `gev` and `gev-editor` binaries. It installs the actual editor under an isolated home, compares registered and direct dumps, and removes the registration.
