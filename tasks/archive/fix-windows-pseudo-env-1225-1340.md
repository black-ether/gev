Agent: Pi
Start time: 2026-12-25 13:40:34 +0800
End time: 2026-12-25 13:42:18 +0800

- Outcome: done — Windows hidden pseudo environment entries are now dropped as one class before prepared-environment validation; targeted and full CLI binary unit suites pass; committed locally.

## Requirements checklist

- [x] Drop all `=`-prefixed Windows pseudo environment entries before validation
- [x] Update regression coverage for hidden pseudo entries while preserving malformed ordinary environment rejection
- [x] Reproduce the defect and verify the fix with affected local tests
- [x] Complete the task record, commit and archive; no unrelated documentation changes

## What changed

- `cli/src/prepare/shell_scope.rs`: replaced `is_drive_pseudo_name` (matched only `=X:` drive entries) with `is_pseudo_name`, which drops every Windows `=`-prefixed hidden pseudo entry (`=C:`, `=::`, etc.) from the captured host environment before `validate_prepared_env`. Ordinary-name validation, duplicate/case-insensitive rejection and UTF-16/NUL checks remain unchanged.
- `cli/src/tests.rs`: extended `se3_c1_pins_invocation_directory_and_filters_discovery_environment` with `=::`, `=1:` and `=C:extra` entries and asserts no `=`-prefixed entries remain in the pinned scope; removed those hidden pseudo entries from the malformed ordinary environment rejection list while keeping `bad=name`, NUL value, lone-surrogate UTF-16 and case-insensitive duplicate rejection.

## How

- Live reproduction on Windows PowerShell: an inherited Cygwin/MSYS `=::=::\` entry reached `shell_scope::pin`, where the old `is_drive_pseudo_name` filter left it in place and `validate_prepared_env` rejected the name containing `=`. The ask then reported `SHELL is enabled but execution is unavailable: the inherited shell environment is invalid` and advertised no tools (recorded session `20261225-053610-18f4685b150e7e2c`). Git Bash and a filtered-child-environment launcher worked.
- Established the baseline guard with the existing `se3_c1_windows_rejects_malformed_ordinary_environment_entries` test, which previously required `=::`, `=1:` and `=C:extra` to be rejected.
- Fixed the mismatch by classifying all leading-`=` Windows names as hidden pseudo entries and dropping them at capture, consistent with the existing drive-pseudo handling and the prepared-environment contract that accepts only ordinary names. Provider compatibility findings from manual testing remain out of scope.

## Verification

- Pre-edit baseline: `cargo test --manifest-path cli/Cargo.toml --bin gev se3_c1_windows_rejects -- --quiet` passed 1/1, pinning the old rejection behavior.
- Post-edit targeted: `cargo test --manifest-path cli/Cargo.toml --bin gev se3_c1 -- --quiet` passed 6, 0 failed, 1 ignored.
- Post-edit full affected suite: `cargo test --manifest-path cli/Cargo.toml --bin gev -- --quiet` passed 198, 0 failed, 3 ignored.
- `git diff --check` passed.
- The pin-level regression supplies `=::`, `=1:` and `=C:extra` with a resolvable shell fixture and verifies `pin` succeeds and the pinned environment contains none of them; malformed ordinary entries still fail with `the inherited shell environment is invalid`. Did not rerun the live provider loop because this fix changes only host environment preparation.

## Left over

- Pre-existing untracked owner research report `docs/Pi-style context compaction and overflow recovery for Gev.md` was left untouched.
- No push was performed; commit is local on branch `feat/agent-cli-usability`.
- Step 5 provider compatibility findings observed during manual testing (Groq replaying the stream `channel` extra, OpenRouter 404) were not changed.

## Original prompt


yes, follow Flowwork.md and do the fix
