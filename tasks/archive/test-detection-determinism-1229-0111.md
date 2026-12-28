Agent: Pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-29 01:11:17 +0800
End time: 2026-12-29 01:16:04 +0800

- Outcome: Detection tests no longer assume async detection results have landed at a fixed point; all are deadline-polled and deterministic. No production change was needed or made.

## Requirements checklist

- [x] Audit detection tests for fixed-point assumptions in async detection arrival.
- [x] Make failure-note test poll/wait for note with deadline; assert note appears exactly once and ask does not fail.
- [x] Make failed identity-change retry test wait for retry attempt/result with deadline.
- [x] Audit and make deterministic: detected_window_arms_from_round_two..., tagging/switch test, never-blocks test.
- [x] Do not change production semantics unless note can genuinely be lost; report separately if so.
- [x] Windows-native verification only: named suites once, full ai lib, detection tests 20 iterations.
- [x] Commit on feat/config-core; do not push, dispatch CI, or merge.

## What changed

- `ai/src/session/detection_tests.rs` only:
  - Added optional chat-response gating to the HTTP stub and shared `start_turn`, `drive_started_turn`, `release_gate`, and deadline-based `poll_until` helpers.
  - `detection_failure_notes_once_in_stats_line_and_does_not_fail_ask`: holds the first chat reply until the failure note is absorbed via polling, then completes the turn; asserts the note is on the first stats line once, the ask answers, and no second note or retry occurs.
  - `failed_detection_retries_after_config_identity_change`: same deterministic note wait for turn one; after model switch, waits with deadlines for the second `/models` attempt and for the detected window to apply.
  - `detected_window_arms_from_round_two_and_caches_with_detected_comment`: holds round-one chat reply until detection applies, so round two arms deterministically.
  - `detected_window_is_tagged_and_ignored_after_model_switch`: replaces the fixed 20-poll loop with deadline polling until the stale result is absorbed, verifies it was cached but not applied to the new model, then deadline-polls the new model result.
  - `detection_never_blocks_the_first_answer`: after releasing the detection gate, deadline-polls for the session result and cache instead of only checking the file.
  - `no_cache_target_skips_detection_entirely`: removed the fixed 50 ms sleep; asserts no detection worker/request directly.

## How

Test-only synchronization: start the turn, poll `Session::poll` with a deadline until the detection note/result is observed, release the stub gate, then finish driving the turn. No production semantics changed. The failure note is not genuinely lost if late: it stays in `pending_context_note` and is emitted once on the next completed turn's stats line instead of the already-finished turn's line.

## Verification

Windows-native only; base `feat/config-core` at `4680d73` plus this test-only working-tree change.

- `cargo test --manifest-path ai/Cargo.toml --lib` — 772 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out.
- `cargo test --manifest-path ai/Cargo.toml --lib session::detection_tests` × 20 iterations — each iteration 6 passed; 0 failed; total 120 passed / 120 executed; 0 failures.

## Left over

Push not performed (not authorized by Jojo); CI not dispatched; merge not performed. No production changes.

## Original prompt
