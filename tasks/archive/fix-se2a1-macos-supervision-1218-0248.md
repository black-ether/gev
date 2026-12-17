# SE2a.1 CI corrective — macOS process-group signaling failure

## Report

- Outcome: done locally; consolidated correction ready; CI platform acceptance pending.
- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-18 02:48:32 +0800
- Completed: 2026-12-18 03:53:04 +0800
- Base revision: `8ebf7d3`; latest inspected corrective revision: `a44f83dfd9071c62b706ebd32a0772bff97f3450`
- Related accepted task record: `tasks/archive/feat-se2a1-unix-supervision-1218-0115.md`
- Confirmed root causes and fixes:
  1. Spawn handshake classification race: failing assertions printed actual outcome `Exited(127)` for the invalid-cwd and missing-executable cases. The child wrote its pre-exec failure record and exited after the parent's periodic `step_handshake` read returned `EAGAIN` but before `observe_leader` reported the exit; the loop then classified a natural exit. `unix.rs` now factors `handshake_terminal_cause` and resolves a pending handshake after observing leader exit (`resolve_handshake_after_exit`) before selecting `Natural`: a complete failure record yields `SpawnFailed`, malformed/incomplete or still-unresolved handshake yields `Uncertain`, and a clean EOF yields natural exit. Added deterministic unit tests for failed record, clean EOF, incomplete record and unresolved pending handshake, plus an integration stress loop (`spawn_failure_handshake_survives_leader_exit_race`, 64 iterations x 2 spawn-failure specs). Before the re-check was added, the stress loop reproduced `missing cwd iteration 39 misreported as Exited(127)` under CPU contention.
  2. Darwin stopped-process semantics: Intel macOS reports a default-disposition stopped child terminated by `SIGTERM` (`waitid` code 2/`CLD_KILLED`, status 15) rather than Linux's pending-until-`SIGCONT` behavior. The probe now separates `ExitObservation::NoEvent`/`NonTerminal` from `Terminal`, keeps Linux strict pending and no-`WEXITED` assertions, allows Darwin either immediate `SIGTERM` termination or pending-then-`SIGCONT` termination, and retains strict termination/reclamation checks (`CLD_KILLED`/`SIGTERM`, `WIFSIGNALED`/`WTERMSIG`, pid and group `ESRCH`) plus the stopped-child `SIGKILL` check and unchanged TERM-ignoring KILL-escalation fixtures.
- Implementation locations: `ai/src/exec/unix.rs` (handshake resolution, precedence/limitation docs, unit tests); `ai/tests/se2a1_unix.rs` (failure diagnostics, stress regression); `ai/tests/se2a1_unix_probes.rs` (`ExitObservation`, platform-aware stopped probe).
- WSL filesystem/build-cache check: Linux checkout `/mnt/c/Users/ncode/scripts/gev` and Cargo target `/mnt/c/Users/ncode/scripts/gev/target` reside on 9p (Windows filesystem); `CARGO_TARGET_DIR` is unset; no warm Linux-native target cache was found. Migration is deferred per instruction (no cold native rebuild, no target clean).
- Verification (Debian WSL, Linux 6.6.87.2-microsoft-standard-WSL2, final code, all exit 0):
  - Targeted compile (`cargo test --manifest-path ai/Cargo.toml --no-run --lib --test se2a1_unix --test se2a1_unix_probes --test se2a1_unix_reclamation`): 233.16 s wall (Cargo reported 3m53s).
  - Targeted test execution (`cargo test --manifest-path ai/Cargo.toml --lib --test se2a1_unix --test se2a1_unix_probes --test se2a1_unix_reclamation`): 13.70 s wall including 4.87 s Cargo fingerprint; lib 371 passed (4.44 s), `se2a1_unix` 15 passed (3.58 s), `se2a1_unix_probes` 5 passed (0.25 s), `se2a1_unix_reclamation` 1 passed (0.33 s); 0 failed.
  - Repeated stress verification: compiled `se2a1_unix` test binary, 100 rounds of `spawn_failure_handshake_survives_leader_exit_race`: 12,800 failed-spawn executions, 0 failures, 29.48 s wall.
  - Broader AI regressions once (`cargo test --manifest-path ai/Cargo.toml --all-targets`): compile `--no-run` 357.03 s wall (Cargo 5m56s); test execution 16.55 s wall; 476 passed, 0 failed, 1 ignored (release perf probe) across lib and all integration targets.
- CI reference: run `50143837282` (workflow `test`, status queued at submission; not polled): https://github.com/black-ether/gev/actions/runs/50143837282 on corrective commit `aba5c8e4f3ac9afaa24ab44d0a6ed2b6b98d8c93`.
- Remaining/platform uncertainties: macOS ARM tests were cancelled in run `50136903010`, so neither ARM validation nor final macOS/Windows/Linux acceptance is claimed; CI must confirm both macOS runners for the new probe, handshake resolution and cleanup. WSL-native build-cache migration is deferred; timings reflect the 9p cache. No release rebuilds, installer tests or extension lifecycle tests were run in this correction.

## Original prompt

check what cause the failure and fix it

X shell-execution test · 50127292600
Triggered via push about 14 minutes ago

JOBS
✓ installer (macos-15-intel) in 10m51s (ID 154564895094)
X test (macos-15) in 4m51s (ID 154564895522)
  ✓ Set up job
  ✓ Run actions/checkout@v4
  ✓ Run dtolnay/rust-toolchain@stable
  ✓ rrg (root package)
  ✓ gev-editor (tui package)
  X gev-ai (ai package)
  - gev-ai dependency boundary (resolved closure)
  - gev (cli package)
  - gev dependency boundary (resolved closure)
  ✓ Post Run actions/checkout@v4
  ✓ Complete job
✓ lifecycle (ubuntu-latest) in 4m48s (ID 154564895600)
X test (macos-15-intel) in 12m12s (ID 154564895680)
  ✓ Set up job
  ✓ Run actions/checkout@v4
  ✓ Run dtolnay/rust-toolchain@stable
  ✓ rrg (root package)
  ✓ gev-editor (tui package)
  X gev-ai (ai package)
  - gev-ai dependency boundary (resolved closure)
  - gev (cli package)
  - gev dependency boundary (resolved closure)
  ✓ Post Run actions/checkout@v4
  ✓ Complete job
✓ test (windows-latest) in 9m5s (ID 154564895745)
✓ test (ubuntu-latest) in 7m5s (ID 154564895747)
✓ lifecycle (windows-latest) in 5m27s (ID 154564895755)
✓ installer (windows-latest) in 9m0s (ID 154564895821)
✓ lifecycle (macos-15) in 4m55s (ID 154564895897)
✓ installer (macos-15) in 5m16s (ID 154564895906)
✓ installer (ubuntu-latest) in 4m21s (ID 154564896018)
✓ lifecycle (macos-15-intel) in 12m18s (ID 154564896081)

test(macos-15-intel) gev-ai
failures:

---- descendant_ignoring_term_is_killed_after_bounded_grace stdout ----

thread 'descendant_ignoring_term_is_killed_after_bounded_grace' (39650) panicked at tests/se2a1_unix.rs:497:5:
grace was not observed: elapsed 13.759542ms
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- invalid_executable_and_working_directory_are_spawn_failures stdout ----

thread 'invalid_executable_and_working_directory_are_spawn_failures' (39671) panicked at tests/se2a1_unix.rs:281:5:
assertion `left == right` failed
  left: Failed("kill(-8928, signal 15) failed: Operation not permitted (os error 1) (errno 1)")
 right: Complete

---- stopped_descendant_is_killed_after_bounded_grace stdout ----

thread 'stopped_descendant_is_killed_after_bounded_grace' (39699) panicked at tests/se2a1_unix.rs:516:5:
grace was not observed: elapsed 12.075417ms


failures:
    descendant_ignoring_term_is_killed_after_bounded_grace
    invalid_executable_and_working_directory_are_spawn_failures
    stopped_descendant_is_killed_after_bounded_grace

test result: FAILED. 10 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s

Error: Process completed with exit code 101.



test(macos-15)
error: test failed, to rerun pass `--test se2a1_unix`
test escaped_process_retaining_output_pipe_does_not_block_return ... ok

failures:

---- descendant_ignoring_term_is_killed_after_bounded_grace stdout ----

thread 'descendant_ignoring_term_is_killed_after_bounded_grace' (39650) panicked at tests/se2a1_unix.rs:497:5:
grace was not observed: elapsed 13.759542ms
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- invalid_executable_and_working_directory_are_spawn_failures stdout ----

thread 'invalid_executable_and_working_directory_are_spawn_failures' (39671) panicked at tests/se2a1_unix.rs:281:5:
assertion `left == right` failed
  left: Failed("kill(-8928, signal 15) failed: Operation not permitted (os error 1) (errno 1)")
 right: Complete

---- stopped_descendant_is_killed_after_bounded_grace stdout ----

thread 'stopped_descendant_is_killed_after_bounded_grace' (39699) panicked at tests/se2a1_unix.rs:516:5:
grace was not observed: elapsed 12.075417ms


failures:
    descendant_ignoring_term_is_killed_after_bounded_grace
    invalid_executable_and_working_directory_are_spawn_failures
    stopped_descendant_is_killed_after_bounded_grace

test result: FAILED. 10 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s

Error: Process completed with exit code 101.

## Scope-changing follow-up prompt — SE2a.1 Targeted Stabilisation

# SE2a.1 — Targeted Stabilisation

Repository: `C:\Users\ncode\scripts\gev`

Branch: `shell-execution`

Initial implementation: `3cadcc52b436efcc830211e358f9e0dbc4f3265d`

Latest inspected corrective revision: `a44f83dfd9071c62b706ebd32a0772bff97f3450`

Relevant task records:
- `tasks/archive/feat-se2a1-unix-supervision-1218-0115.md`
- `tasks/current/fix-se2a1-macos-supervision-1218-0248.md`

Verify the actual branch tip before editing.

## CI evidence

Previous correction:
https://github.com/black-ether/gev/actions/runs/50132766378

Latest correction:
https://github.com/black-ether/gev/actions/runs/50136903010

Two outstanding failures have been identified.

### A. Spawn handshake classification race

Ubuntu failure:

`invalid_executable_and_working_directory_are_spawn_failures`

At `ai/tests/se2a1_unix.rs:301`, the invalid working-directory case does not return SpawnFailed.

Investigate `ai/src/exec/unix.rs`, particularly the ordering between step_handshake and observe_leader.

Hypothesis: the child writes a pre-exec failure record and exits after the parent's handshake check but before its leader-exit check. The supervisor prematurely selects a natural exit.

Confirm the cause before editing. Print the actual outcome in failing assertions.

Resolve the handshake before classifying an observed exit. Preserve the distinction between provable spawn failure, natural exit and uncertain execution.

Add deterministic race coverage and repeated stress verification.

### B. Darwin stopped-process semantics

Intel macOS failure:

`probe_stopped_process_and_errno_behavior`

The probe expects SIGTERM to remain pending on a stopped process, but Darwin reports a terminal event with code 2 and status 15.

Distinguish platform-specific intermediate observations from the required process-supervision guarantees.

Do not require Darwin to reproduce Linux-specific signal semantics.

Do not weaken assertions concerning actual termination, ownership, cleanup or reader reclamation.

## Verification discipline

Check whether the Linux checkout and Cargo target directory reside on the WSL-native filesystem. Avoid repeated cold builds and preserve the existing build cache.

Run the three SE2a.1 test targets during corrections.

Do not repeatedly rebuild all release binaries or rerun installer and extension lifecycle tests while investigating these two failures.

Do not clean the Cargo target directory without a concrete reason.

Record compilation time separately from test execution time.

Submit one consolidated correction after targeted Linux tests pass. Record the CI reference and stop polling.

The full platform acceptance gate remains required.

## Scope

No SE2a.2 or SE2a.3 implementation.

No Session, collector, redaction or daemon redesign.

Do not modify the CI workflow in this corrective task. CI optimisation will be handled separately.

Report confirmed root causes, exact correction, regression evidence and remaining platform uncertainties.

## Scope-changing follow-up note — independent remote verification

Remote state independently checked:

- Branch shell-execution remains at a44f83dfd9071c62b706ebd32a0772bff97f3450.
- CI run 50136903010: 7 passed, 2 failed, 2 cancelled, 1 running.
- Ubuntu and Intel macOS have the two known failures.
- ARM macOS tests were cancelled, not failed or verified.

Your proposed handling of the stopped-process probe is appropriate. Preserve strict termination and reclamation assertions, including the TERM-ignoring fixtures that exercise KILL escalation.

Review your existing uncommitted handshake correction and regression tests rather than restarting the investigation.

Check the WSL filesystem and existing build caches. If there is no warm Linux-native target cache, do not initiate a large cold rebuild solely for optimisation during this correction. Record the current build timings and defer migration if necessary.

Run the three targeted SE2a.1 test targets. Run affected broader AI regressions once after the correction is consolidated.

No release rebuilds, installer tests, extension lifecycle tests or additional speculative research.

Submit one corrective commit, record CI and stop polling. Report actual measured evidence rather than further hypotheses.
