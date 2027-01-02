Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-27T20:48:57+08:00
End time: 2026-12-27T20:51:24+08:00

- Outcome: Raised only the context-bound shortcut test's turn-end wait deadline to 60 s with all checks unchanged, committed separately, pushed with the investigation record, and measured the same trimming case in a release build.

## Requirements checklist

- [x] Raise only `native_context_bound_shortens_newest_batch_and_keeps_later_sends_available`'s wait deadline to 60 s, keeping its checks unchanged.
- [x] Do not change product code.
- [x] Commit separately and push with the investigation record.
- [x] Measure the same trimming case in a release build and report the time.

## What changed

- `ai/tests/se1_shell.rs`: added `drive_until_within(session, stop, timeout)` and `wait_turn_end_within(session, timeout)` while keeping the existing `drive_until`/`wait_turn_end` at their 20 s default for every other test. Both `wait_turn_end` calls inside `native_context_bound_shortens_newest_batch_and_keeps_later_sends_available` now pass `Duration::from_secs(60)`. The stop predicate, assertions, and all other checks are unchanged; no product code changed.

## How

- Parameterized the existing polling helper's timeout, preserved its 20 s wrapper for all other call sites, and switched only this test's two waits to 60 s.

## Verification

- Debug target (`cargo test --manifest-path ai/Cargo.toml --test se1_shell native_context_bound_shortens_newest_batch_and_keeps_later_sends_available -- --exact --nocapture`): passed, 1 passed / 0 failed, finished in 27.79 s.
- Release target (`cargo test --release --manifest-path ai/Cargo.toml --test se1_shell native_context_bound_shortens_newest_batch_and_keeps_later_sends_available -- --exact --nocapture`): passed, 1 passed / 0 failed, test harness time **1.65 s** (monitored repeat 1.59 s).
- Same trimming case measured from `events.jsonl` in the release build:
  - first trimmed follow-up: `native_batch` 12:51:18.011 -> follow-up `request_start` 12:51:18.525 = **0.514 s** (debug measurement was 17.50 s)
  - second send trim: turn 6 `turn_end` 12:51:18.603 -> turn 7 `turn_start` 12:51:19.200 = **0.597 s** (debug measurement was 18.55 s)
- `git diff --check` clean; only `ai/tests/se1_shell.rs` changed among code files.

## Left over

- None. No product code changed.

## Original prompt


Raise only this test's deadline to 60 s and keep its checks unchanged. Commit it separately and push it with the investigation record. Then measure the same trimming case in a release build and report the time. Don't change product code yet.
