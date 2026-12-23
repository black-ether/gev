**Done.** SE3-B1 is complete on `feat/se3-b-lifecycle`. Authorized SHELL requests now dispatch directly when an executor and scope are available. The approval API is gone. Session and the private CLI driver preserve request timing, usage and redacted dispatch details without changing daemon v8.

**Verification.** Windows and Linux ext4 passed the locked AI, CLI and editor suites, CLI integration tests and production checks. One Linux thread-count probe failed once, then passed in isolation and in the full parallel rerun. macOS and CI were not run.

**Stopped at B1.** No B2 work, merge or production shell attachment. The branch was pushed and the working tree is clean.

Agent: Codex
Completed: 2026-12-23T18:32:51+08:00
Started: 2026-12-23T17:53:14+08:00 (first clock capture after opening Flowork and requested plan sections)

## Requirements

- [x] Direct dispatch and removal, including native consumer migration
- [x] Preserve incremental observation, safe dispatch metadata and request timing
- [x] Verify locally, archive, commit and push B1 only

## Local verification

Started from a clean `feat/se3-b-lifecycle` at `e34ff45b1ad8b2f09352aaa183577bb9e30e9256`, matching origin. The implementation is `f3891c114b7584e4d061f08d9d6389665f66182d`. Follow-up `e293c0d5d3a9755801b5756b160e18bc83c6b0e9` adds tests for blocked trace delivery and disappearing cwd, updates the engineering notes and checks the record. Production code was unchanged.

Windows native and Debian WSL2 ext4 used locked Cargo commands with each package's Cargo.toml and default harness parallelism. Linux used clean detached worktrees and the native checkout's Cargo target because the primary ext4 worktree had unrelated edits in custody.rs and unix.rs. Those edits were left intact.

- Focused runs covered AI session guards and timing, se1_shell, se3_a_admission, Linux se2a3_unix, CLI driver ordering and daemon frame replay. Both platforms passed all 48 `--lib exec::custody` tests. Windows also passed `check --all-targets` for AI, the PowerShell 7 fidelity test and the native exit-code and CreateProcessW admission probes. Linux passed the fork counter probes.
- Ran `test --all-targets --no-fail-fast` for AI, CLI and TUI, plus `test --all --no-fail-fast` for CLI. Ran production `check --lib` for AI and `check --bins` for CLI and TUI without test-support. The Windows normal/build feature trees also excluded gev-ai test-support.
- The broad Linux run used f3891c1. The changed AI lib and se1_shell targets were rerun on e293c0d. Windows ran the broad suites starting at f3891c1 and repeated the full AI suite on e293c0d. Counts below are the latest passing result for each target. CLI counts are shown once for the two equivalent runs.
- Windows initially rejected an inherited environment name before native acquisition. Rerunning Cargo with an explicit environment and Git for Windows bin first on PATH resolved it. After additional builds, three Windows console probes exceeded the OS command length while enumerating dependency directories in the shared target. All passed in a fresh task-owned Cargo target. The shared build products were preserved.
- The initial Linux se2a3_unix run saw 14 process threads against a baseline of 13 in `reclaimer_thread_exits_after_facade_drop_and_drain`. It passed in isolation and in the complete default-parallel 51-test rerun without code changes. The initial variance remains unexplained.
- Nine Linux editor Git tests failed when parallel fixtures changed HOME, breaking the local wrapper’s executable lookup. The complete suite passed at default parallelism with the same Debian Git 2.47.3 binary and its exec and template directories selected by absolute path.
- Source audit and `git diff --check` passed. No shell decision API, pending state, new denial producer or production executor attachment was found. The legacy denial remains a JSON fixture. No real-provider smoke, ignored performance or release bundle tests, macOS arm64/x86_64 runs or CI dispatch. A dash denotes zero tests compiled for that platform.

| Package and target | Windows | Linux ext4 |
|---|---:|---:|
| ai / lib | 650 | 467 |
| ai / ai_client | 11 | 12 |
| ai / ai_host_proof | 5 | 5 |
| ai / ai_real_provider | 2 | 2 |
| ai / ai_session | 16 | 16 |
| ai / ai_stored | 3 | 3 |
| ai / c1_downgrade_gate | 1 | 1 |
| ai / se1_collector_memory | 1 | 1 |
| ai / se1_collector_perf | 0 (1 ignored) | 0 (1 ignored) |
| ai / se1_shell | 48 | 46 |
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
| cli / main | 169 (2 ignored) | 171 (2 ignored) |
| cli / cli_ask | 14 | 14 |
| cli / cli_command | 11 | 13 |
| cli / cli_delegate | 26 | 27 |
| cli / cli_model | 4 | 4 |
| cli / cli_pipes | 49 | 68 |
| cli / cli_recovery | 1 | 1 |
| cli / cli_setup | 3 | 3 |
| tui / lib | 744 | 744 |
| tui / main | 7 | 7 |
| tui / ai_a7a | 5 | 5 |
| tui / golden | 2 | 2 |
| tui / highlight | 9 | 9 |
| tui / state_cli | 2 | 2 |

## Original prompt

```
Implement SE3-B1. Follow Flowork.

Branch: `feat/se3-b-lifecycle`
Baseline: `e34ff45b1ad8b2f09352aaa183577bb9e30e9256`

Use `docs/SE3-B-IMPLEMENTATION-PLAN.md` as the primary implementation plan.

Initially read:
- Baseline and limits
- B1 — Direct dispatch and removal
- Incremental observation contract across B
- Native verification for implementation
- Decisions for review
Read L1–77 for the B1 implementation.
Read L174–186 for native verification and the stop condition.
Read referenced documentation and relevant source as needed. Do not preload unrelated implementation plans or historical task records.

The plan has already been reviewed and amended. Proceed directly with implementation rather than producing another plan.

Complete B1 only. Verify the affected behavior locally, commit and push the implementation and required Flowork record.

Do not begin B2, dispatch CI, merge the branch or enable production shell attachment.

Stop at the B1 completion gate. Escalate material conflicts with the approved design rather than silently expanding scope.
```
