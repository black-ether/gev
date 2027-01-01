Agent: Codex
Start time: 2027-01-01 18:47:41 +08:00
End time:

- Outcome:

## Requirements checklist

- [x] Add strict native exact edit declaration and decoding, preserving provider replay and argument limits.
- [x] Resolve the independent edit profile switch and opt in ordinary embedded asks and local continuations.
- [x] Preserve native-only execution, pinned paths and command generation.
- [x] Order shell and schedule around edit barriers, preserving custody, cancellation, diagnostics and file tracking.
- [ ] Verify focused protocol, shell, schedule and CLI cases, and compare release size.

## What changed

- Expose exact edits in ordinary embedded CLI asks and local continuations.
- Add the independent `edit_tool` profile setting, including capture, source display, set and reset.
- Order shell admission and schedule settlement around each advertised edit, including malformed edits.

## How

- Move A1's strict argument decoder to the native protocol boundary. The existing stream bound, provider IDs, recorded-argument decoder and protocol identifier cover edit calls.
- Grant runtime permission in ordinary CLI drivers and resolve relative paths through the pinned execution scope or session start directory. Prose-shaped calls on those drivers receive the native tool nudge.
- Keep edit writes synchronous. Visit at most one edit per poll and retain committed writes in a complete tool exchange when cancellation lands. Preserve the immediate edit diagnostic through output and request trimming.
- Observe Git worktree changes at shell segment boundaries. An already dirty tracked file can change with identical status and numstat. An untracked file can change while its line count and binary classification stay the same.

## Verification

- Base `eedad85` on `feat/edit-exact-core`. Created `feat/edit-native-cli` for A2.
- Windows release binary under the same locked release build and Rust 1.100.0 was 13,903,360 bytes before and 14,018,048 bytes after, an increase of 114,688 bytes.
- Native Windows integration targets passed: `ai_client` 13, `ai_native_wire` 26, `se1_shell_file_tracking` 7, `se1_shell_native` 16, `se1_shell_parallel` 11, `cli_ask` 46 and `cli_command` 12. Native request projection unit filter passed all 8. CLI binary unit target passed 329 and ignored 3. Editor test targets passed compilation.

## Left over

- Complete focused CLI schedule and daemon wire regressions and the native Linux cross-check.

## Original prompt
