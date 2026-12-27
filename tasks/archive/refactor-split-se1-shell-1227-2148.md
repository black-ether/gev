Agent: pi
Start time: 2026-12-27 21:47:36 +0800
End time: 2026-12-27 21:54:24 +0800

- Outcome: Split `ai/tests/se1_shell.rs` into 16 behaviour-focused test files plus a shared included harness, moved the code verbatim, updated live references, and verified the same 94 tests exist and pass. Committed separately.

## Requirements checklist

- [x] Split `ai/tests/se1_shell.rs` into smaller files by behaviour.
- [x] Move code only: no changes to assertions or product code.
- [x] Confirm the same tests exist before and after.
- [x] Confirm the tests pass before and after; test count unchanged.
- [x] Search workflows, scripts, Cargo manifests, docs and source for references before renaming test files.
- [x] Update live references and leave archived records alone.
- [x] Commit separately and archive the task record.

## What changed

- Replaced `ai/tests/se1_shell.rs` with behaviour-focused integration test files: `se1_shell_foundation.rs`, `se1_shell_limits.rs`, `se1_shell_recording.rs`, `se1_shell_raw_output.rs`, `se1_shell_custody.rs`, `se1_shell_logger_attachment.rs`, `se1_shell_windows.rs`, `se1_shell_native.rs`, `se1_shell_context_bound.rs`, `se1_shell_collector.rs`, `se1_shell_collector_native.rs`, `se1_shell_parallel.rs`, `se1_shell_parallel_spool.rs`, `se1_shell_events.rs`, `se1_shell_file_tracking.rs`, and `se1_shell_turn_summary.rs`.
- Added `ai/tests/support/se1_shell_harness.rs`, included verbatim by each test binary for shared stubs, session setup, fixtures, timing/event readers, and executor helpers.
- Updated live references in `ai/tests/se1_embedded_log.rs`, `ai/tests/se3_a_admission.rs`, `docs/ENGINEERING.md`, `docs/Pi-style context compaction and overflow recovery for Gev.md`, and the live `docs/SE2B1-*` / `docs/SE3-*` plans. Left `tasks/archive/` and `docs/archive/` records untouched.
- No product source files changed.

## How

Sliced the original file's top-level helper and test blocks into exact line ranges, assembled the shared harness and each behaviour file without editing test bodies or assertions, and deleted the original test target. Added only per-file module docs, shared-harness include scaffolding, and warning allowances for included helpers. Renamed suite references to the `se1_shell_*` family and path references to the applicable split file or shared harness.

## Verification

- Reference search before rename covered workflows, scripts, Cargo manifests, docs and source. No `.github/`, `scripts/`, or Cargo manifest references to `se1_shell` existed. Archived records were preserved unchanged.
- Test inventory before: `cargo test --locked --manifest-path ai/Cargo.toml --test se1_shell -- --list` reported `94 tests, 0 benchmarks`. Saved sorted test names: 94.
- Test inventory after: listed all 16 new targets; 94 test names; sorted `diff` against before inventory is empty.
- Before run: `cargo test --locked --manifest-path ai/Cargo.toml --test se1_shell` -> exit 0; 94 passed, 0 failed, 0 ignored (35.39 s). Helper child reported 1 passed, 93 filtered.
- After run: all 16 new targets in one locked cargo test invocation -> exit 0; aggregate top-level counts 8+5+6+5+3+6+15+9+5+7+10+4+5+2+2+2 = 94 passed, 0 failed, 0 ignored. Custody helper child reported 1 passed, 4 filtered as before.
- Code-move check: all 1157 original assertion lines occur unchanged in the split files; all original non-blank lines are present except the section-divider comment `// ---- 17. SE1-C2 regressions (B2-P, B3-S, B1-C) ----`. No product source (`ai/src`, `cli/src`, `tui/src`, root `src`) changed.
- `cargo check --locked --manifest-path ai/Cargo.toml --all-targets` -> exit 0; only pre-existing warnings (`ailog` unused variable, `se1_embedded_log`, `exec/windows.rs` test imports).

## Left over

N/A

## Original prompt
