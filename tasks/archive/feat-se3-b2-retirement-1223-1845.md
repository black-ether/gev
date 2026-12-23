**Done — SE3-B2 is implemented and pushed to `feat/se3-b-lifecycle`.** Retirement now gives each shell worker one joining owner. Reset, cancel and direct Drop do not join a running worker; failed handoffs remain observable and block reuse. B1 direct dispatch and incremental observations are preserved.

**Verification:** The locked AI, CLI and TUI suites, CLI integration tests and production checks passed on Windows and Linux ext4 at `5e36bb7`. The Linux thread-count discrepancy recurred during development. The revised probe identified the actual reclaimer thread and verified its exit, both alone and in the full parallel suite. Transient CLI failures and their reruns are documented below. macOS was not run.

**Stopped at B2.** No B3 work, CI dispatch, merge or production shell attachment. The branch working tree is clean. Record: `tasks/archive/feat-se3-b2-retirement-1223-1845.md`.

Agent: GPT-6.2 Astra
Started: 2026-12-23 18:45:03 +0800
Completed: 2026-12-23 19:54:20 +0800

## Original prompt

Implement SE3-B2. Follow Flowork.

Branch: `feat/se3-b-lifecycle`
Baseline: `e293c0d5d3a9755801b5756b160e18bc83c6b0e9`

B1 is complete. Preserve its direct-dispatch behavior and incremental observation contract.

Use `docs/SE3-B-IMPLEMENTATION-PLAN.md` as the primary implementation plan.

Initially read:
- Baseline and limits
- Incremental observation contract across B
- B2 — Session retirement and worker ownership
- Native verification for implementation
- Decisions for review

Read the B1 implementation record and relevant source. Load other referenced sections only as needed.

Pay particular attention to waiter ownership, termination, failed handoff, direct Drop, idempotent retirement and deterministic lifecycle races.

B1 encountered an unexplained Linux thread-count failure in `reclaimer_thread_exits_after_facade_drop_and_drain`, which passed in isolation and on a full parallel rerun. Account for this observation when verifying B2 thread lifetimes. Do not classify new failures as pre-existing without evidence.

Proceed directly with implementation. No additional planning document.

Complete B2 only. Verify locally, archive, commit and push.

Do not begin B3, dispatch CI, merge the branch or enable production shell attachment.

Stop at the B2 completion gate.

## Requirements

- [x] Check B1 baseline and preserve direct dispatch and observations.
- [x] Implement session retirement and worker ownership, including failed handoff and Drop.
- [x] Prove deterministic races and verify thread lifetimes on Windows native and Linux ext4. Darwin targets are not locally available.
- [x] Archive, commit, push and stop at B2.

## Implementation and evidence

Entry was clean on the assigned branch, tracking `58b5d6e`. Its only difference from the requested `e293c0d` baseline was archiving the B1 record. No dependency, executable, production route, daemon protocol or platform execution policy was added. The shared WSL checkout had unrelated `ai/src/exec/custody.rs` and `ai/src/exec/unix.rs` edits. Linux ran from a task-owned detached ext4 worktree using the native Cargo target; those edits were left alone.

- A live worker contains one pinned handle, its receiver and a separate non-cloneable waiter ticket. The waiter is started before the worker. Disconnection means disarm or consume the already-published slot, never discard a handle. An offering-side unwind guard finishes publication; a claiming-side guard either parks the unconsumed handle or preserves evidence after join. Normal poll takes only a finished worker and uses the same join-result recovery as transfer. Neither Session teardown nor its waiter shuts down the executor.
- Last-watch release and terminal publication classify ownership under the slot lock. Orphaned in-flight entries are weak; settlement or proven registry ownership removes them. Unowned failure has an indexed process-lifetime root. Failure enumeration contains only IDs, stage and fixed reason. An existing/mismatched/missing token is not settlement, and abandonment replies must identify the pinned row. Registry recovery after the joiner's single pass is caller-driven.
- Cancellation signals and disconnects the active provider before bookkeeping. Repeated cancellation does not pop prior history or duplicate a request end. Drop transfers without joining or running turn-end bookkeeping. The owner invalidates its generation before cancellation, keeps the retiring driver, and checks the Session hold, retained failures, deposit-authority count and charged rows before replacement. Ordinary dispatch still relies on atomic backend reserve. Reset preserves identity and counters; replacement attaches only the original executor Arc to a fresh identity/scope.
- Tests cover gated provider Done, pre-reserve and queued-result workers, poll/retire winners, disarm/worker launch failure, sender disconnect, offering unwind, waiter failure before/after claim, post-send panic, terminal publication and last observer in both orders. Per-instance exit acknowledgements, counts and weak probes check termination independently of process-wide thread totals. Fault subprocesses drop external references and inspect the one retained root. A surviving watch recovers a late token, rejects mismatches, acknowledges once and stays settled across eviction. An orphan with an unresolved registry row performs one lookup and exits. Private owner tests retire two distinct generations with the same local execution ID; an empty resource view before reserve cannot authorize replacement.
- O3 uses registry-scoped gates at the real lock attempts, closed-before-snapshot, bind and reserve-before-insert. Both shutdown orders and ordinary-reserve-before-bind are forced. The reserve winner keeps its Running control alive until shutdown observes and cancels it; the losers get closed refusals. The production A predicate and native backends are untouched.

### Verification findings and corrections

- Two Linux transferred-custody tests initially failed because the new watch rejected explicit registry abandonment before terminal publication. Restored the identity-checked registry operation without releasing the worker barrier early. Both failures passed targeted reruns and the full parallel suite.
- The Linux reclaimer probe passed alone and in one parallel run, then failed in another at **15 threads vs 14**. This did not establish whether the extra thread was its reclaimer. The revised test runs the count in a dedicated subprocess, positively identifies the live named reclaimer in `/proc/self/task`, and requires *that TID* to disappear as well as the process count to return to baseline. Focused and full parallel runs passed. This does not attribute B1's unexplained count to a specific thread.
- A separate native foreign-reap run observed `OwnershipLost` and the explicit `waitid ... ECHILD while the owned leader was unreaped` detail, not a message containing the word “ownership”. Verified this exact observation branch in `ai/src/exec/unix.rs`; the test now accepts that specific evidence too, retaining its no-later-signal, member-liveness, shutdown and abandonment checks. No reaper behavior was changed.
- Three Windows console fixture compilations hit OS error 206. The test enumerates dependency output directories in its Rust compiler command. The AI-only task target avoided the oversized command and passed the same suite. The first hand-built minimal Windows environment also selected Git's `link.exe`; restored the native toolchain discovery environment and ran Cargo with an explicit allowlist. All task-owned Windows build targets are disposable; shared targets were not cleaned.
- Linux `cli_delegate` encountered `ETXTBSY` launching freshly staged executables on multiple parallel runs, not a waiter assertion. The PG1 closeout documents this exact failure for `extension_help_lists_the_full_lifecycle_and_malformed_forms_fail`; that history is **not** proof of the cause of every occurrence here. Kept parallel verification and the tests unchanged. Native Linux CLI/editor broad reruns used `CARGO_PROFILE_TEST_DEBUG=0` (smaller copied fixture executables) and absolute Debian git, exec and template paths. Counts below reflect full passing target runs, not isolated successes substituted for a parallel target.
- Two intermediate Windows production checks straddled the edit changing `PollObligation` and `retain_unconfirmed` together, so they compiled mismatched signatures and failed. Only closed-revision checks count below.
- On the final Windows CLI run, `a8e_model_add_stored_provider_completes_and_answers` observed no resolved key at `cli/src/tests.rs:2833`, before invoking the ask. The same test passed alone and in the complete default-parallel CLI rerun, without source changes; it also passed in `--all`. The transient key lookup remains unexplained, not classified as pre-existing.

### Local verification matrix

Implementation revision: `5e36bb71d7e5c3c4774c0ecb3d1bd5eb5ab35172`. Native Windows x86_64 and Debian Linux x86_64 (WSL2/ext4). Commands used `cargo --locked` resolution via `test --locked` / `check --locked` with `--manifest-path <pkg>/Cargo.toml`:

- Targeted AI tests included `--lib exec::custody` (48/platform), `--lib worker_custody` (6/platform with watchdog fault subprocesses), Session retirement, `se1_shell`, `se3_a_admission`, Unix `se2a3_unix`, `se2h2_unix`, `se2h3b_linux` and Windows `se2b3_windows`; targeted CLI driver/owner tests. Full suites include the Windows native Job/reader, anchor, PowerShell fidelity and native launch probes. Native admission counters and O3 ran at default harness parallelism.
- `test --all-targets --no-fail-fast` for `ai`, `cli`, `tui`; additionally `test --all --no-fail-fast` for `cli`. Counts below are per target, not double-counted across the CLI invocations. A dash means no tests compiled for this OS. Ignored tests are named below, not claimed as passes.
- Production `check --lib` (AI) and `check --bins` (CLI and TUI) without test-support; Windows `check --all-targets` (AI). Normal/build Cargo feature trees and source inspection found no production test-support, embedded-owner instantiation, or new production attachment. No daemon v8 changes. `git diff --check` clean.

| Package / target | Windows passed | Linux passed |
|---|---:|---:|
| ai / lib | 658 | 475 |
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
| cli / main | 170 (2 ignored) | 172 (2 ignored) |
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

### Resources

Removed the detached WSL worktree, task-owned Windows Cargo targets and scratch logs, and 902 Windows native fixture directories (647,252,004 bytes) identified by checkout/target debug provenance, helper source, PID and run interval. No task-only build artifacts are retained. The mixed shared build targets `target/` (9.2 GiB) and `/home/blacketherjojo/src/gev/target` (17 GiB) remain in place by repository policy; these are totals including pre-existing artifacts, not task deltas.

Not run: macOS arm64 and x86_64 (no local Darwin hosts), manual live-provider smoke, ignored release-mode `perf_probe` and bundle-dependent `release_artifact` / `transition_artifacts`. No CI dispatch or milestone acceptance claim. Exit-status precedence and bounded process finish remain B3; B2 provides the retained/in-flight evidence, not an exit-code implementation.
