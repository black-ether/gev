# Current development checkpoint

**Branch** · `development/a8j-macos`, based on A8j.3c (`f6f7867`). The active specification is [A8J.md](extensions/A8J.md). Hana owns A8j.3d on `development/a8j`.

## Implemented

- A8j.4a validated the native filesystem and process mechanisms on both macOS 15 runners. See the [probe run](https://github.com/black-ether/rrg/actions/runs/48266575867), [xattr follow-up](https://github.com/black-ether/rrg/actions/runs/48266897806) and [engineering notes](ENGINEERING.md#darwin-extension-staging-and-launch).
- A8j.4b shares the Unix source walk, advisory lock and argv launcher. Darwin publishes with `renameatx_np(RENAME_EXCL)`, keeps extended attributes in staging and preflights a matching 64-bit executable Mach-O slice. Physical source and home paths retain the linked-ancestor checks. The editor manifest names both Darwin targets. macOS uses exact entry spelling for explicit registry and alias lookup to preserve the contract on case-insensitive volumes.
- The branch workflow runs native probes and `gev-cli` delegation tests on Apple Silicon and Intel, plus the same focused delegation suite on Windows and Linux. It builds the native editor on each macOS runner and compares direct and registered dumps from an isolated home. The local Windows build exhausted disk space and the Debian WSL offline cache lacked crossterm, so CI is the regression environment.

## Next action

The [first integrated run](https://github.com/black-ether/rrg/actions/runs/48267841172) passed on all four runners. Check the native editor smoke and case-sensitive name regression on this commit before handing the branch to Hana for independent verification after A8j.3d.
