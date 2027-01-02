Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-31 10:32:31 +0800
End time: 2026-12-31 10:41:46 +0800

- Outcome: Fixed B1: the daemon job scheduler now waits on the registry condition variable after a failed permit admission instead of retrying while holding the job registry lock. Regression tests cover no busy retry and list/cancel/stop responsiveness during a held client permit, and the focused daemon tests passed.

## Requirements checklist

- [x] Wait for a permit-release notification without holding the job registry lock
- [x] No lost wakeups
- [x] Respond to daemon stop and job cancel while waiting
- [x] Regression test for no busy retry
- [x] Regression test for list/cancel responding during a long client turn
- [x] Run focused daemon tests
- [x] Commit and push once; do not watch or poll CI

## What changed

`cli/src/daemon/jobs.rs`: the due-agent admission failure branch now waits on the queue's `changed` condition variable instead of `continue`-ing the scheduler loop. The wait atomically releases the job registry lock, and every relevant notifier (`Lifecycle::release` through `wake_scheduler`, control cancel/submit, and shutdown claim) takes the registry lock before notifying, so a release between the failed `try_admit` and the wait is not lost. Waiting on the shared condition variable also wakes for daemon stop and job cancellation.

`cli/src/daemon/jobs.rs` tests: added two regression tests using test-only lifecycle admission/check seams to force the client-permit race deterministically. `agent_scheduler_waits_for_permit_release_without_busy_retry` verifies the scheduler performs no recheck or retry while the permit is held. `agent_scheduler_wait_does_not_block_list_cancel_or_stop` verifies `list`, `cancel` and a busy-stop refusal all respond while a long client permit is held, and that the scheduler does not recheck admission during the wait.

`cli/src/daemon.rs`: added test-only (`#[cfg(test)]`) lifecycle hooks and counters used by those deterministic race regressions; production behavior is unchanged apart from the scheduler wait fix.

## How

The scheduler still selects a due agent job under the registry lock. If `Lifecycle::try_admit()` fails because a client ask acquired the permit between the activity check and admission, the scheduler now calls `self.changed.wait(registry)`. Condvar wait releases the registry mutex while blocked and reacquires it on wake. Because `wake_scheduler` (permit release), control cancellation, and `claim_shutdown` all acquire the registry lock before notifying the same condvar, the failed-admission check and the sleep cannot interleave with a lost notification. On wake the loop re-evaluates job state, cancellation and shutdown as before.

## Verification

Baseline at the unfixed scheduler loop, with the new regressions first: both tests failed deterministically. `agent_scheduler_waits_for_permit_release_without_busy_retry` observed `checks=2->2` (an immediate retry/recheck after failed admission), and `agent_scheduler_wait_does_not_block_list_cancel_or_stop` timed out because the scheduler held the registry lock while rechecking, blocking `list`.

After the fix:

- `cargo test --manifest-path cli/Cargo.toml --bin gev daemon:: -- --test-threads=8` — 36 passed, 0 failed, 293 filtered out (includes all `daemon::jobs::tests`).
- `cargo test --manifest-path cli/Cargo.toml --bin gev agent_scheduler_ --quiet` — 2 passed, 0 failed, repeated 5 times (10/10).
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_jobs` — 2 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_control_submits_and_gets_jobs_during_an_active_ask` — 1 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_shell_jobs_pin_submitter_context_and_run_in_parallel` — 1 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes scheduled_agent` — 4 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_status_and_stop_refusal_while_busy` — 1 passed, 0 failed.
- `git diff --check` — clean (one line-ending advisory only).

No full workspace suite or CI run was requested; CI was not watched or polled.

## Left over

None.

## Original prompt


Slice 8 added daemon agent jobs that queue for the same execution
permit as client asks. Bug B1: when a client ask takes the permit
between the scheduler's checks, the scheduler retries immediately
while holding the job registry lock. It uses a full CPU for the
whole client turn, and jobs list/cancel/self-cancel block.

Fix: wait for a permit-release notification without holding the
registry lock, with no lost wakeups, and still respond to daemon
stop and job cancel. Add a regression test for no busy retry and
for list/cancel responding during a long client turn.

Run the focused daemon tests. Commit and push once; do not watch
or poll CI. Report the cause, the change and what was verified. Follow Flowork
