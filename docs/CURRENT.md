# Current development checkpoint

**Branch** · `development/a8j-macos`, based on A8j.3c (`f6f7867`). The active specification is [A8J.md](extensions/A8J.md). Hana owns A8j.3d on `development/a8j`.

## Implemented

- A8j.4a validated the native filesystem and process mechanisms on Apple Silicon and Intel. See the [Darwin probe run](https://github.com/black-ether/rrg/actions/runs/48266575867), [quarantine probe run](https://github.com/black-ether/rrg/actions/runs/48266897806) and [engineering notes](ENGINEERING.md#darwin-extension-staging-and-launch).
- A8j.4b shares the Unix source walk, advisory lock and argv launcher with macOS. Darwin publishes with `renameatx_np(RENAME_EXCL)`, preserves extended attributes in staging and preflights a matching 64-bit executable Mach-O slice. Source and home use physical paths. Explicit registry and alias lookups require exact directory-entry spelling on macOS. The editor manifest covers both Darwin targets.

## Verification

[Branch CI for a1c08e4](https://github.com/black-ether/rrg/actions/runs/48268635607) passed the `gev-cli` delegation suite on macOS 15 Apple Silicon (29), macOS 15 Intel (29), Linux (27) and Windows (25). Both macOS jobs passed the native probe and the real `gev-editor` install, list, registered-versus-direct dump and removal smoke. The local Windows build exhausted disk space and the Debian WSL offline cache lacked crossterm, so the regression results come from CI.

## Next action

Hana independently verifies the integrated work after A8j.3d and A8j.4b. The full regression gate and final acceptance remain with that verification.
