Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-27T20:39:53+08:00
End time: 2026-12-27T20:45:32+08:00

- Outcome: Root cause identified. This is a timing/deadline failure caused by repeated full-request serialization in `trim_to_fit`, not a lost outcome or product correctness race. No code changed.

## Requirements checklist

- [x] Investigate the macOS GitHub CI failure in `native_context_bound_shortens_newest_batch_and_keeps_later_sends_available`.
- [x] Identify the root cause with evidence.
- [x] Make no code changes; investigation only.

## What changed

No code changed. Only this investigation record was added and archived.

## How

- Pulled the full failed job log for run 52099159939 (job 161107516695, `macos-15-intel`, head `f9c21ab`) via `gh run view --job ... --log` and correlated the failure output with `ai/tests/se1_shell.rs` and `ai/src/session/native.rs`.
- Ran the same test natively on Windows isolated (full CPU and 1-CPU affinity) and captured its logger event timeline using `GEV_TMP_DIR` without modifying source.

## Verification

**Failure mechanics (source + CI log):**

- Failure is in the first `wait_turn_end(&mut session)` after the two tool calls (`ai/tests/se1_shell.rs:4001`), inside `drive_until` (`se1_shell.rs:518-535`): 20 s deadline, checked only after `session.poll()` returns (`assert!(Instant::now() < deadline, "timed out waiting; outcomes so far: {out:?}")` at line 529).
- The captured outcomes contain the complete tool turn up to `Notice("context trimmed — dropped 5 oldest complete exchanges; shortened 2 newest-batch results")`, but no `TurnEnded` and no error/disconnect/refusal.
- The fixture sends a pinned user question of `8 * 1024 * 1024 - 20 * 1024` bytes (~8.37 MiB), with 5 setup exchanges and two 50 KiB newest-batch tool results (`se1_shell.rs:3958-4058`).
- On tool settlement, one synchronous `Session::poll()` runs `commit_native_batch` (`ai/src/session/native.rs:1556`) -> `build_outbound` (`native.rs:1601`) -> `trim_to_fit` (`native.rs:345-497`) before emitting the trim `Notice` (`record_projection` in `session.rs:1868`) and dispatching the follow-up (`native.rs:1628`).
- `trim_to_fit`'s fit gate `request_fits` (`native.rs:191-193`) calls `serialize_request` (`native.rs:175-189`), which rebuilds `build_native_request_body` and serializes the entire ~8.4 MiB request again. For this fixture: initial fit check + drop loop over 5 complete exchanges + post-loop check + cap check + 16-step binary search over the 50 KiB newest-batch result cap + final check = about 26 full ~8.4 MiB serializations (plus the initial serialization) inside a single `poll`.
- In debug builds this synchronous poll is expensive enough to consume the test's 20 s deadline. `drive_until` cannot observe the follow-up's `TurnEnded` because the deadline has already expired when that one `poll()` returns with the `Notice` outcome; hence the failure snapshot stops exactly at the trim notice.

**CI timeline (`macos-15-intel`, job 161107516695):**

- `se1_shell` test binary started `11:19:12.304`; failing test marked `FAILED` at `11:19:46.549`; suite result `91 passed; 1 failed`, finished in 34.26 s.
- Same test passed in earlier isolated reruns around 31-32 s per archived task records; its runtime is dominated by the two near-8 MiB trim passes, so the 20 s per-wait bound is only marginal on fast hosts and crosses on slower Intel/loaded CI.

**Local event-timeline confirmation (Windows native, no source changes):**

- Isolated test passed in 27.99 s on all CPUs and 28.40 s pinned to 1 CPU.
- Captured `events.jsonl` timestamps during a passing run:
  - Turn 6 `turn_start` `12:44:04.878` -> `request_start` `06.383` (1.5 s initial ~8 MiB build/log)
  - `native_batch` `12:44:06.535` -> follow-up `request_start` `12:44:24.034` = **17.50 s synchronous gap** inside `build_outbound`/trim + dispatch logging (only ~0.1 s of that is follow-up request/end; `request_end` at `24.117`, `turn_end` at `24.121`).
  - After turn 6 `turn_end` `24.121` -> turn 7 `turn_start` `42.670` = **18.55 s gap** during the second `send`'s pre-dispatch trim.
- The first `wait_turn_end` locally took ~17.7 s after the batch settled, just under the 20 s cap; the same path on the slower macOS Intel CI runner pushed it past 20 s.

**Root cause:** The test's fixed 20 s `drive_until` deadline is shorter than the synchronous, unoptimized-build trim cost for its deliberately near-8 MiB pinned question. `trim_to_fit` re-serializes the full request on every fit/binary-search probe, so one `poll()` can take >20 s on slow CI; the test then times out after receiving the trim notice but before observing the follow-up `TurnEnded`. Not a lost wakeup, race, or product state corruption.

## Left over

- No fix applied per investigation-only request. Follow-up options (not done): raise/decouple the test wait deadline for the 8 MiB fixture, or reduce `trim_to_fit`'s repeated full-request serialization (e.g. measure deltas/cached base size). Temporary logs/scratch were removed.

## Original prompt


there's also a test failure on macos on github CI, could you look into it and indentify the root cause? no code change, investagation only

failures:

---- native_context_bound_shortens_newest_batch_and_keeps_later_sends_available stdout ----

thread 'native_context_bound_shortens_newest_batch_and_keeps_later_sends_available' (65094) panicked at tests/se1_shell.rs:529:9:
timed out waiting; outcomes so far: [AnswerCompleted { usage: Some(Usage { prompt_tokens: Some(10), completion_tokens: Some(2), cost: None, raw: Some(Object {"completion_tokens": Number(2), "prompt_tokens": Number(10)}) }), disposition: ToolBatch }, ExecutionStarted { execution_id: ExecutionId(1), command: "echo big" }, ExecutionStarted { execution_id: ExecutionId(2), command: "echo big" }, ExecutionCompleted { execution_id: ExecutionId(1), result: ExecResultSummary { outcome: "exited", exit_code: Some(0), signal: None, reason: None, duration_ms: 0, timeout_clamped: false, cleanup: "complete", cleanup_reason: None, raw_bytes_observed: 51200, sanitised_bytes_produced: 51200, retained_bytes: 51200, omitted_bytes: 0, sanitised_lines_produced: 1, retained_lines: 1, omitted_lines: 0, capture: "complete", cleanup_failure: None, stream: None } }, NativeToolSettled { invocation_id: InvocationId(1), execution_id: ExecutionId(1), status: Succeeded }, ExecutionCompleted { execution_id: ExecutionId(2), result: ExecResultSummary { outcome: "exited", exit_code: Some(0), signal: None, reason: None, duration_ms: 0, timeout_clamped: false, cleanup: "complete", cleanup_reason: None, raw_bytes_observed: 51200, sanitised_bytes_produced: 51200, retained_bytes: 51200, omitted_bytes: 0, sanitised_lines_produced: 1, retained_lines: 1, omitted_lines: 0, capture: "complete", cleanup_failure: None, stream: None } }, NativeToolSettled { invocation_id: InvocationId(2), execution_id: ExecutionId(2), status: Succeeded }, Notice("context trimmed — dropped 5 oldest complete exchanges; shortened 2 newest-batch results")]
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    native_context_bound_shortens_newest_batch_and_keeps_later_sends_available

test result: FAILED. 91 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 34.26s
