# SE2a.1 CI corrective — macOS process-group signaling failure

## Report

- Outcome: local fixes done; second CI verification pending. First CI rerun `50132766378` passed all 13 `se2a1_unix` macOS tests (including spawn failures, TERM-ignoring and stopped descendants, and the bounded grace); only two platform probes failed and are now fixed.
- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-18 02:48:32 +0800
- Completed:
- Base revision: `8ebf7d3`
- Related accepted task record: `tasks/archive/feat-se2a1-unix-supervision-1218-0115.md`
- Root causes fixed:
  1. Darwin returns `EPERM` for `kill(-pgid, SIGTERM)` when the owned process group contains only the unreaped zombie leader, whereas Linux returns success. Spawn-failure cleanup (`invalid_executable_and_working_directory_are_spawn_failures`) signaled the group after the failed child had already exited and treated the Darwin `EPERM` as a cleanup failure. Cleanup now observes the leader before deciding to signal, and a failed group signal is accepted only after confirming the leader exited and zero live owned members remain; real signal failures with live targets still report failure. Direct leader fallback handles `ESRCH`/`EPERM` group responses.
  2. Background-descendant test fixtures used `/bin/sh -c "... & ...; exit 0"`; macOS `/bin/sh` HUP/CONTs background jobs when exiting, so TERM-ignoring and stopped descendants died before the supervisor could exercise the TERM->grace->KILL path (elapsed ~12-13 ms instead of 2 s grace). Linux dash left them alive. Fixtures now compile a single-threaded helper that forks the descendant, waits for readiness/stopped state, and exits without signaling; descendants ignore HUP in addition to TERM where intended, and the escaped fixture ignores HUP.
  3. Darwin probe observed `waitid(... WEXITED|WNOWAIT|WNOHANG)` reporting a pending `CLD_STOPPED` event for a stopped child rather than only a zero `si_pid` (probe run 50132766378). `observe_leader` now treats `CLD_STOPPED`/`CLD_CONTINUED` as non-terminal observations instead of an unexpected-code failure, and the stopped probe asserts no terminal event is reported and uses a cleanup guard so panics cannot leave a stopped child behind. Added `stopped_leader_is_killed_after_bounded_grace` regression coverage.
  4. Probe tests fork children without exec while Rust runs tests in parallel; children inherited other probes' pipe descriptors, so a concurrently alive child held the write end and `poll` after parent close returned timeout instead of `POLLHUP`. Probes now serialize with a shared mutex so only the current probe's child exists during descriptor checks.
  5. Probe group-signaling assertions now record Darwin's zombie-only `EPERM` behavior (`kill(-pgid,0)` 0 or `EPERM`, `kill(-pgid,SIGTERM)` `-1/EPERM`) while Linux keeps strict 0, live-descendant signaling remains 0 on both, and post-reap is `ESRCH`.
- Local verification (Debian WSL, final code): focused `se2a1_unix` 14 passed, `se2a1_unix_probes` 5 passed, `se2a1_unix_reclamation` 1 passed (0 failed); full AI `--all-targets` regression run in progress after cache rebuild; Windows compile checks passed after first fix and Unix module/probes are cfg-gated.
- CI reference: first rerun `50132766378` (macOS `se2a1_unix` 13/13 passed; probes 3/5, failures fixed); second rerun pending push.
- Remaining: second macOS CI confirmation; full AI suite rerun; final archive/report update.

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
