**SE3-B3 is complete and pushed to `feat/se3-b-lifecycle`.** The private owner shuts down the executor once within a shared three-second budget. Unresolved custody takes exit code 3 while preserving the original status and committed answer. Diagnostic acknowledgement has a separate 100 ms limit.

**Verified at `26d720f`** on Windows and Linux ext4. The locked AI, CLI and TUI suites, CLI integration tests and production checks passed. The Windows executor group passed after filtering the inherited environment. macOS was unavailable.

**Stopped at B3.** The branch working tree is clean. No D work, CI dispatch, merge or production shell attachment. [Archived record](https://github.com/black-ether/gev/blob/feat/se3-b-lifecycle/tasks/archive/feat-se3-b3-shutdown-1223-2235.md)

# SE3-B3 bounded process shutdown

Agent: Codex
Started: 2026-12-23T22:35:16+08:00
Completed: 2026-12-23T23:05:00+08:00

## Original prompt

```
Implement SE3-B3. Follow Flowork.

Branch: feat/se3-b-lifecycle
Baseline: aab022cea51926df994739df0b193edef466fe2f

B1 and B2 are complete. 

Use docs/SE3-B-IMPLEMENTATION-PLAN.md as the primary implementation plan.

Initially read:
- Baseline and limits
- B3 — Bounded process shutdown
- Native verification for implementation
- Decisions for review
Read the B2 implementation record and inspect the relevant worker custody, Session retirement and embedded owner interfaces. Consult other plan sections only as needed.

Pay particular attention to:
- Exactly-once executor shutdown and partial initialization failures.
- Shared shutdown deadline and exit-status precedence.
- Unresolved worker ownership even when the native registry is empty.
- Retained failures, pending publication and deposit authorities.
- Bounded diagnostic delivery and preservation of the original answer.
- Deterministic tests for failure paths and shutdown races.
Preserve B1 direct dispatch, incremental observation, B2 retirement semantics and SE3-A admission guarantees.

Proceed directly with implementation. No additional planning document or repository cleanup.

Complete B3 only. Verify affected behavior locally, run the required regression suites, archive, commit and push.

Do not begin D, dispatch CI, merge the branch or enable production shell attachment.

Stop at the B3 completion gate.
```

## Requirements

- [x] Preserve executor shutdown decisions and scoped worker failure evidence
- [x] Implement bounded process shutdown and deterministic lifecycle tests
- [x] Verify native shutdown and regression suites at the B3 gate

## Implementation and verification evidence

Started on the requested clean branch at `aab022cea51926df994739df0b193edef466fe2f`, equal to origin. The initial check read Flowork and the plan heading index before the timestamp. The Windows checkout held the implementation. Linux used a task-owned detached worktree on Debian WSL2 ext4 and its native Cargo target. The two existing edits in the shared Debian checkout were left in place.

- `41468d7` preserves a reportless executor Outstanding through Session and exposes the B2 failure index filtered by executor Arc, including the difference between an orphan still joining and a retained failure. A terminal summary stays available when the last observer is gone.
- `26d720fd2b1bcae1a10a35b047c86bac1eb7d089` is the implementation under test. The private owner constructs a fresh Driver and holds the bound platform executor before attachment. One consuming finish surrounds all post-bind returns and recoverable drive unwinds. Session receives the remaining shutdown budget once. Only a missing installation or a definite None permits the direct call. Uncertain delegation fails closed. Unix owner creation is process-local and one-shot. Windows retains its existing anchor.
- The host samples the B2 hold, Session reports, scoped roots, pending authorities and concrete resources in order. The three-second monotonic budget includes retirement, shutdown and any further sampling. The full decision and rows remain separate from a redacted stderr projection limited to eight rows and 4 KiB. A dedicated non-inheritable duplicate, bounded queues and one 100 ms acknowledgement window keep a stalled writer out of custody. Answer disposition is captured immediately after poll, before user callbacks, and delivery consumes the completion. The original status, worker summaries and health remain independent.
- The CLI test harness shares the private source and uses isolated, watchdog-bounded processes. It exercises native exit 7, 0/1/130 versus 3, repeated stop, failed setup, refusal and cap retry, provider errors and disconnect, emission failure, timeout, unwind, attachment refusal, uncertain delegation and post-close refusal. It checks actual shutdown/abandon counts, answer bytes, exit and duration, private descriptors, failed logging via a stub and full/closed stderr. Synthetic resource transitions in the test-only registry probe use real reservation, rollback, deposit accounting and shutdown without manufacturing OS leases. The AI custody suite covers the underlying lease transitions and publication races. Other gates use the real waiter before reserve and after send, missing token, worker panic without a row and a dropped last watch. Injected elapsed time exercises zero and two milliseconds remaining. Real registry and retirement deadline fixtures each require at least 2.9 s, allow 2 s scheduling tolerance on the combined 3 s wait, and separate the acknowledgement time from a 20 s outer watchdog.
- No new dependency, executable, production attachment, launcher, daemon protocol, logging policy or ordinary ask timeout change. Production logger isolation, piped embedded ask, panic-hook handling and actual Ctrl+C remain outside B3. Explicit waits exclude blocked answer stdout, OS and scheduling delays, provider and credential I/O, abort and forced death.

### Local checks

Both x86_64 platforms used locked Cargo commands with `--manifest-path <package>/Cargo.toml` and default parallel tests. Targeted CLI runs used `--bin gev -- embedded replacement_waits` and `--test se3_embedded`. Targeted AI runs included `--lib worker_custody`, `--lib exec::custody`, `se1_shell`, `se3_a_admission`, Windows `--lib exec::windows` and `se2b3_windows`, Linux `se2a3_unix`, `se2h2_unix` and `se2h3b_linux`. Windows also ran AI `check --all-targets`. Production feature trees with normal and build edges excluded test-support on both systems.

An initial Windows executor run passed 184 and failed six console/resource tests on an unrepresentable inherited environment name before acquisition. Repeated the full group with an explicit environment allowlist and the same AI-only build target. All 190 passed, including PowerShell fidelity, and the full AI run passed under that environment. No admission or test assertion was relaxed. Linux CLI and TUI tests used `CARGO_PROFILE_TEST_DEBUG=0` and Debian Git paths as in B2.

All-target runs used `test --locked --all-targets --no-fail-fast` per package, plus CLI `test --locked --all --no-fail-fast`. Production checks used `check --locked --lib` for AI and `check --locked --bins` for CLI and TUI. Counts below are per target, without double-counting repeat runs or nested helpers. A dash means no cases compiled for that OS. The Linux reclaimer TID test passed in both the targeted and parallel full runs.

| Package / target | Windows passed | Linux passed |
|---|---:|---:|
| ai / lib | 659 | 476 |
| ai / ai_client | 11 | 12 |
| ai / ai_host_proof | 5 | 5 |
| ai / ai_real_provider | 2 | 2 |
| ai / ai_session | 16 | 16 |
| ai / ai_stored | 3 | 3 |
| ai / c1_downgrade_gate | 1 | 1 |
| ai / se1_collector_memory | 1 | 1 |
| ai / se1_collector_perf | 0 (1 ignored) | 0 (1 ignored) |
| ai / se1_shell | 52 | 50 |
| ai / se2a1_unix | — | 17 |
| ai / se2a1_unix_probes | — | 5 |
| ai / se2a1_unix_reclamation | — | 5 |
| ai / se2a2_unix | — | 18 |
| ai / se2a3_unix | — | 51 |
| ai / se2b3_windows | 4 | — |
| ai / se2h2_unix | — | 7 |
| ai / se2h3a_macos_probes | — | — |
| ai / se2h3b_linux | — | 11 |
| ai / se2h3b_macos | — | — |
| ai / se3_a_admission | 4 | 3 |
| cli / main | 176 (2 ignored) | 177 (2 ignored) |
| cli / cli_ask | 14 | 14 |
| cli / cli_command | 11 | 13 |
| cli / cli_delegate | 26 | 27 |
| cli / cli_model | 4 | 4 |
| cli / cli_pipes | 49 | 68 |
| cli / cli_recovery | 1 | 1 |
| cli / cli_setup | 3 | 3 |
| cli / se3_embedded | 12 | 12 |
| tui / lib | 744 | 744 |
| tui / main | 7 | 7 |
| tui / ai_a7a | 5 | 5 |
| tui / golden | 2 | 2 |
| tui / highlight | 9 | 9 |
| tui / state_cli | 2 | 2 |

No local Darwin hosts were available for macOS arm64 or x86_64. Manual live-provider smoke, ignored release-only `perf_probe` and bundle-dependent `release_artifact` and `transition_artifacts` were not run. No CI or milestone acceptance claim.

Removed the detached ext4 worktree, dedicated Windows AI target, native fixture directories and scratch logs. Shared Cargo targets remain in place. The source diff passes `git diff --check`. The verbatim prompt above preserves a trailing space on the B1/B2 line.
