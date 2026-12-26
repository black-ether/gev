Agent: Pi
Start time: 2026-12-26 10:51:00 +0800 CST
End time: 2026-12-26 10:58:00 +0800 CST

- Outcome: Fixed execution_end ordering by stamping completion at executor result handoff and preventing later completions from bypassing an earlier completed worker's teardown.

## Requirements checklist

- [x] Take completion stamp where the executor result is produced/handed off, before post-completion bookkeeping.
- [x] Guarantee execution_end order follows completion stamps in full-suite runs.
- [x] Change nothing else in execution/custody/history behavior.
- [x] Re-run gev-ai lib, se1_shell, se1_embedded_log, cli_pipes with counts and runner exit codes.
- [x] Ordering test passes in a full se1_shell run.

## What changed

- Removed `CompletionFinalizer` and its worker-closure `Drop` stamp.
- Stamped completion immediately after the executor result is produced/handed back, before metadata normalization, channel send, and the test return gate.
- Updated `poll_execution_result` to wait for the earliest-stamped completed worker to finish teardown before recording any later completion, preserving completion order under scheduling delays.

## How

- The worker now assigns the completion sequence from the shared counter at the result-production point, so post-completion work cannot reorder stamps.
- Poll selects the minimum completion stamp among completed workers; if that worker is not yet joinable, poll stops for that pass instead of recording a later completion first.

## Verification

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 680 passed, 0 failed; helper subprocess invocations each 1 passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 77 passed, 0 failed; ordering test passed in the full run; helper child 1 passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 51 passed, 0 failed.

## Left over

- Not pushed or merged (authorization not requested).

## Original prompt
