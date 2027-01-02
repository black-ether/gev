Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-27T21:20:05+08:00
End time: 2026-12-27T21:22:26+08:00

- Outcome: Investigation complete, no code changed. The test relies on sleep timing to establish completion order; `gev` normally records completion order via completion stamps rather than harvest order when two workers finish between polls, with one narrow un-stamped publication race noted below.

## Requirements checklist

- [x] Investigate `parallel_batch_executes_concurrently_and_preserves_invocation_order` on macOS Intel (`execution_end` order call_2, call_0, call_1 vs expected call_2, call_1, call_0).
- [x] Determine whether the test relies on sleep timing.
- [x] Determine whether gev records harvest order instead of completion order when two calls finish between polls.
- [x] Check the CI failure log for earlier occurrences.
- [x] Report before changing code (no code changes).

## What changed

No code changed. Only this investigation record was added and archived.

## How

- Read the test at `ai/tests/se1_shell.rs:5625-5742`, the worker completion/poll path in `ai/src/session.rs:2524-2542,2811-2955`, and terminal logging in `ai/src/exec/terminal.rs:347-358`.
- Pulled the current failed job log (`gh run view 52112288840 --job 161137881737 --log`, head `f940770`, `macos-15-intel`) and inspected the failure around `ai/tests/se1_shell.rs:5733`.
- Checked `C:\Users\ncode\Downloads\gev-ci-failure-log.md` and repository history/archived records for earlier occurrences.

## Verification

**Test timing dependency (yes):**

- `parallel_batch_executes_concurrently_and_preserves_invocation_order` uses a Condvar only to ensure all three siblings have entered the executor and to gate the *start* of sleeps (`ai/tests/se1_shell.rs:5642-5674`).
- Actual completion order is then encoded solely by `std::thread::sleep`: `echo three` sleeps 10 ms, `echo two` sleeps 50 ms, `echo one` sleeps 100 ms (`se1_shell.rs:5675-5682`), with the test expecting `call_2, call_1, call_0` (`se1_shell.rs:5729-5741`).
- The `state.completed` entries are pushed before the sleeps, so a thread can be delayed after notifying/before sleeping, or be delayed by the scheduler after its sleep expires. The margin between `echo two` (call_1) and `echo one` (call_0) is only 50 ms. On loaded macOS Intel CI, a scheduling delay >50 ms lets call_0 return before call_1, producing exactly the observed `[call_2, call_0, call_1]` flip. The other assertions (concurrency, results, history order, execution_start admission order) all passed.

**Does gev record harvest/admission order when two calls finish between polls?**

- In the normal case, no. Each worker stamps its completion sequence immediately after `executor.execute` returns and before sending the result (`ai/src/session.rs:2526-2536`).
- `poll_execution_result` selects the finished/stamped worker with the minimum `completion_order` and explicitly breaks instead of harvesting a later completion when the earliest-stamped worker has not finished teardown (`ai/src/session.rs:2813-2851`). `finish_live_worker` joins in that selected order and `terminal::finish` writes `execution_end` (`ai/src/session.rs:2854-2955`, `ai/src/exec/terminal.rs:347-358`). Thus if two workers have both stamped and finished between polls, the lower completion stamp is logged first regardless of `exec_live` admission index.
- Narrow caveat: the stamp is published in two separate atomics (`completion_counter.fetch_add` then `worker_completion_order.store`, `session.rs:2530-2531`), and the poll filter ignores a worker with stamp 0 that is not yet `is_finished()` (`session.rs:2819-2822`). A worker descheduled after returning from the executor but before the store can therefore be skipped for one poll while a later-stamped/finished worker is recorded first. That is a real completion-stamp visibility window, not general harvest-order recording; it still requires the same kind of long scheduler/preemption delay and does not explain a normal two-completed-between-polls case. The primary explanation for this CI failure remains the test's 50 ms sleep margin.

**CI failure log / history:**

- Current failure: run `52112288840`, job `161137881737` (`macos-15-intel`, head `f940770`), test binary result `91 passed; 1 failed`, finished in 44.29 s; panic at `tests/se1_shell.rs:5733` with `left: [call_2, call_0, call_1]`, `right: [call_2, call_1, call_0]`.
- `C:\Users\ncode\Downloads\gev-ci-failure-log.md` (last modified 19:52, before this 21:00 run) contains no earlier occurrence of `parallel_batch_executes_concurrently_and_preserves_invocation_order`; all listed failures before it are other tests/queue cancellations.
- Repository history: the test was introduced in `cca6379` ("Implement parallel native SHELL execution core", 2026-12-26 10:32); `1001ab67` ("Order execution_end stamps at result handoff", 2026-12-26 10:57, archived in `tasks/archive/fix-execution-end-ordering-1226-1058.md`) was an earlier ordering fix that moved stamping to executor result handoff and made poll wait for the earliest completed worker's teardown. No earlier CI-failure-log entry for this test exists.

## Left over

- No code changed; awaiting direction before fixing. If fixing later, the test's sleep-based completion ordering (or the narrow two-atomic stamp publication window) are the identified places to address.

## Original prompt


start a new flowork task.
Investigate parallel_batch_executes_concurrently_and_preserves_invocation_order on macOS Intel. Actual execution_end order was call_2, call_0, call_1; expected call_2, call_1, call_0. Determine whether the test relies on sleep timing, or whether gev records harvest order instead of completion order when two calls finish between polls. Check the CI failure log for earlier occurrences. Report before changing code.

log from github ci test (macos-15-intel):

failures:

---- parallel_batch_executes_concurrently_and_preserves_invocation_order stdout ----

thread 'parallel_batch_executes_concurrently_and_preserves_invocation_order' (66389) panicked at tests/se1_shell.rs:5733:5:
assertion `left == right` failed: execution_end follows completion order
  left: [String("call_2"), String("call_0"), String("call_1")]
 right: [String("call_2"), String("call_1"), String("call_0")]
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    parallel_batch_executes_concurrently_and_preserves_invocation_order

test result: FAILED. 91 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 44.29s
