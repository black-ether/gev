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


Pi prompt — detection test determinism (CI 52339625845)
Branch: feat/config-core at 4680d73. Hana accepted the fix round subject
to CI. Full CI run 52339625845: macOS test green, macos-15-intel
queue-cancelled, exactly one ai-lib failure on each of ubuntu and windows —
different detection tests (excerpt attached: CI-52339625845-FAILURES.md):
ubuntu: detection_failure_notes_once_in_stats_line_and_does_not_fail_ask
  panicked at detection_tests.rs:300 — "failure note in first stats line"
  (588 passed, 1 failed)
windows: failed_detection_retries_after_config_identity_change
  panicked at detection_tests.rs:462 (771 passed, 1 failed)
Ether Linux run of the same head: ai all targets green. Shape is a timing
race in the tests: detection result/note arrival is async, assertions assume
it has landed by a fixed point (first stats line / immediate retry state).
Under CI load it sometimes hasn't.
Fix test determinism, not production semantics:
Poll/wait with a deadline for the detection note/result instead of
  asserting its presence at a fixed point. The note must still appear
  exactly once and must not fail the ask.
Same for the identity-change retry test: wait for the retry attempt/result
  with a deadline; assert it happens, not that it already happened.
Audit the other detection tests for the same fixed-point assumption
  (detected_window_arms_from_round_two..., tagging/switch test,
  never-blocks test) and make them deterministic the same way.
No production change unless you find the note can genuinely be lost
  (not just late) — if so, report that separately before fixing.
Verification (Windows-native only, named suites once, no WSL/Linux):
ai lib full, plus run the detection tests repeatedly (e.g. 20 iterations)
to show stability. Report counts. Commit on feat/config-core; push only
if Jojo tells you directly. Do not dispatch CI, do not merge.CI run 52339625845 failure excerpt (feat/config-core 4680d73)
ubuntu test job 161879329799
test session::detection_tests::detection_failure_notes_once_in_stats_line_and_does_not_fail_ask ... FAILED
---- session::detection_tests::detection_failure_notes_once_in_stats_line_and_does_not_fail_ask stdout ----
thread 'session::detection_tests::detection_failure_notes_once_in_stats_line_and_does_not_fail_ask' (13380) panicked at src/session/detection_tests.rs:300:35:
    session::detection_tests::detection_failure_notes_once_in_stats_line_and_does_not_fail_ask
test result: FAILED. 588 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.44s
windows test job 161879330064
test session::detection_tests::failed_detection_retries_after_config_identity_change ... FAILED
---- session::detection_tests::failed_detection_retries_after_config_identity_change stdout ----
thread 'session::detection_tests::failed_detection_retries_after_config_identity_change' (7992) panicked at src\session\detection_tests.rs:462:5:
    session::detection_tests::failed_detection_retries_after_config_identity_change
test result: FAILED. 771 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 70.77s follow Flowork.md
