# Current development checkpoint

**Branch** · `development/a8j`. Last accepted checkpoints: **A8j.3c** (`f6f7867`), with **A8j.3d** (`a0b8cb0`, Hana) and **A8j.4a/4b** (`64b5b97`, Codex, on `development/a8j-macos`) accepted as inputs to this integration. This branch merges `development/a8j-macos` into `development/a8j` and completes **A8j.4c** — integrated cross-platform verification — for acceptance. The active specification is [A8J.md](extensions/A8J.md). Packaging (A9) has not begun.

## Completed (from A8j.3d, Hana)

- A8j.3d was executed as an independent extension developer would experience it: `scripts/extensions/probe.rs` is a standalone native executable compiled with a bare `rustc` (no Cargo project, no gev code), packaged with its own manifest (`example-probe`, contract 1, commands `echo`/`fail`/`probe`) and a declared resource (`data/greeting.txt`). `scripts/extensions/a8j3d_verify.py` drives the public lifecycle of one unchanged `gev` binary under an isolated home and is retained for reuse across supported platforms.
- Lifecycle verified end to end (53/53 checks on Linux): empty-registry listing creates nothing; install copies only declared files and ignores a payload-shipped `.inherit-environment`; reinstall over an existing ID is refused; `list` shows ID, version, contract, commands and `launchable: yes` without creating the data directory; run preserves argv (including a literal `--`), cwd, raw stdin and the exact child exit code (7); the restricted environment contains only `GEV_EXTENSION_DATA_DIR` (no marker, no `HOME`); the declared resource is read from the installed package; a persistent counter in the data directory increments across runs, survives removal, and resumes after reinstall; an alias dispatches ahead of ordinary question routing and a stale alias fails with exit 1 instead of falling through to AI; `--inherit-env` reinstall exposes the ambient environment; final removal deletes the registration and its inheritance grant while preserving data, aliases, shared configuration and the source package.
- AI core verified after removal in the same isolated home: `--help`/`--version`, clean no-provider diagnostics for `model list` and ask (no hang, no prompt), then a loopback stub provider (env auth) answering an ask on stdout and a `-c` generation that prints the command and executes nothing. Standalone `rrg` verified separately: outline and `--json` output.
- Official editor migration exercised separately in a second isolated home: `gev open` before registration fails with the registry diagnostic; the multi-target `tui/extension.toml` with only one platform's binary does **not** install — the corrected single-target package installs with `--inherit-env`, lists launchable, and `gev open --dump` / `gev ext run gev-editor open --dump` match direct `gev-editor --dump` byte for byte; `gev new` routes through the registration; after removal `gev open` fails again with no sibling fallback while direct `gev-editor` is unaffected. The `gev` binary's SHA-256 was identical before and after the whole run.
- Three documentation issues from review are corrected: the migration guide now gives single-target assembly instructions (the repository manifest is multi-target and only installs with every declared binary present); `launchable: yes` is documented as package validation passing, not guaranteed successful execution; registered aliases are documented as taking precedence over ordinary question routing (built-ins and leading AI flags still win). The same corrections are reflected in `README.md` and `docs/ARCHITECTURE.md` §6.1.

## Completed (from A8j.4a/4b, Codex)

- A8j.4a validated the native filesystem and process mechanisms on Apple Silicon and Intel. See the [Darwin probe run](https://github.com/black-ether/rrg/actions/runs/48266575867), [quarantine probe run](https://github.com/black-ether/rrg/actions/runs/48266897806) and [engineering notes](ENGINEERING.md#darwin-extension-staging-and-launch).
- A8j.4b shares the Unix source walk, advisory lock and argv launcher with macOS. Darwin publishes with `renameatx_np(RENAME_EXCL)`, preserves extended attributes in staging and preflights a matching 64-bit executable Mach-O slice. Source and home use physical paths. Explicit registry and alias lookups require exact directory-entry spelling on macOS. The editor manifest covers both Darwin targets.

## Active work

A8j.4c integration and its integrated-baseline verification are recorded in the Source and verification section below once the integrated CI gate has run on this branch's tip.

## Source and verification

- Historical evidence (pre-integration, on the separate branches): A8j.3d's Linux pass above (`rrg` 259, `gev-ai` 307, `gev-cli` 163, `gev-editor` 612; release `gev` 9,708,352 B, `rrg` 44,583,168 B, `gev-editor` 53,699,064 B; both boundary checks green) and CI runs 48256295805 / 48265643346 on `f6f7867`; A8j.4b branch CI run 48268635607 passed the `gev-cli` delegation suite on macOS 15 Apple Silicon (29), macOS 15 Intel (29), Linux (27) and Windows (25), with both macOS jobs passing the native probe and the real `gev-editor` install/list/dump/removal smoke. These runs are **not** integrated-baseline verification.
- Integrated-baseline verification for A8j.4c is added here after the four-platform gate runs on the merged tip.

## Next action and open checks

Accept A8j.4c, then assign packaging (A9) separately. Do not begin packaging in this checkpoint.
