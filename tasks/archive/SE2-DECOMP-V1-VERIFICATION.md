# SE2-DECOMP-V1 — Decomposition Verification Record

Status: **ACCEPTED — independent evaluation ACCEPT complete; full test CI and release packaging successful at the exact evaluated revision; D1–D3 accepted and consolidated into `shell-execution`.**

Prepared: 2026-12-21 (CST / +0800), during dispatch closeout; completed for final acceptance 2026-12-21 (CST / +0800).
Repository: `C:\Users\ncode\scripts\gev`
Evaluated branch: `refactor/se2-d3-windows-transport`
Exact evaluated / tested revision: `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c`
Consolidated branch: `shell-execution` (fast-forwarded to `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c`; subsequent changes are documentation-only)
Archived record: `tasks/archive/SE2-DECOMP-V1-VERIFICATION.md`

## Independent evaluation verdicts

- **Hana SE2-DECOMP-E1: ACCEPT — E1–E5 PASS.**
  Report file: `C:\Users\ncode\scripts\gev-docs\SE2-DECOMP-E1-EVALUATION-HANA.md`.
- **Ether SE2-DECOMP-E1: ACCEPT — E1–E5 PASS** (with stated Linux-only execution limitation; native Windows results are implementation-reported).
  Report file: `C:\Users\ncode\scripts\gev-docs\SE2-DECOMP-E1-EVALUATION-Ether.md`.

Both independent reports evaluate the combined D1–D3 decomposition at exact archive tip `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` on `origin/refactor/se2-d3-windows-transport`. No blocking findings or corrective implementation requirements were raised.

Document-location note: the evaluation-report paths named in the dispatch prompt under `gev-docs\context\` were unavailable. Both reports were read from the `gev-docs` root paths above; the Ether report itself records that its intended `context\` path was unreachable and delivered the report for filing there. No report contents were fabricated.

## E1–E5 results

| Checkpoint | Hana | Ether | Basis |
|---|---|---|---|
| E1 — Scope and revision integrity | PASS | PASS | Evaluated tip, linear D1–D3 ancestry and archive tails verified; cumulative diff `d41ea63..a24c9c5` is 36 files under `ai/src/exec/` plus three task records and two equivalence scripts; no dependency, workflow, host-integration or deferred-slice changes; `git diff --check` clean. |
| E2 — D1 mechanical equivalence / test preservation | PASS | PASS | Production bodies untouched; extracted test items/names preserved; 99 path-only test mappings verified (36 custody + 63 Windows inline); helper source and self-spawn names preserved; unconditional seams unchanged; Windows inventory 569→569, Linux inventory 450 matching baseline. |
| E3 — D2 production equivalence and ownership | PASS | PASS | D2 equivalence script PASS at final revision (93/93 items, 108 `pub(super)` tokens, 2 qualified-path adjustments); ownership/Drop/guard/registry-anchor structure preserved; effective visibility unchanged. |
| E4 — D3 transport equivalence and interfaces | PASS | PASS | D3 equivalence script PASS at final revision (54/54 items, 19 `pub(super)` tokens, 0 path adjustments); D2 script still PASS; public/crate-visible surfaces and `transport/tests.rs` preserved; thresholds/encoding/mailbox behavior are matched baseline items. |
| E5 — Independent verification | PASS | PASS (Linux execution; native Windows implementation-reported) | Linux tests/inventory/warnings independently checked at `a24c9c5`; Windows results reported by implementation archives and not independently reproduced on a Windows host. |

## Independent mechanical-equivalence evidence

- **D1:** Hana records the D1 production diff on the five production files as deletions plus 7 inserted module-declaration lines, so production bodies are untouched by construction. Ether independently reconstructed all non-test production items with its own top-level item splitter and found byte-identical items: `exec/mod.rs` 366, `custody.rs` 133, `unix.rs` 373, `windows.rs` 212, `windows/transport.rs` 137; unconditional `custody::test_seams` and `unix::test_seams` inline modules were present ungated at identical positions. Ether also matched 561 extracted test items as token streams under literal-preserving comparison, 145 `#[test]` functions with identical name multisets, 99/99 old→new test path mappings, and the `HELPER_SOURCE` raw literal (6,924 content bytes, SHA-256 `3469531d27045ac2…`; consistent with the archive's 6,931-byte full literal span).
- **D2:** Both evaluators ran `tasks/archive/verify-se2-d2-equivalence.py` at the final revision: **PASS**, 93/93 baseline non-import items matched exactly once, 108 added `pub(super)` tokens, exactly 2 qualified-path adjustments (`crate::exec::custody` references in `registry.rs`). Hana's script assessment confirms normalization only strips added `pub(super) ` tokens and the two accounted path adjustments, requiring exact byte equality otherwise; import wiring was enumerated and inspected. Ether independently reproduced per-file `pub(super)` counts (handle 16, lease 63, registry 3, acquisition 8, native 12, spec 5, supervision 1 = 108), confirmed no duplicate top-level names across the seven D2 modules behind the private root globs, and confirmed transport/reader/combined/custody/unix/exec-mod/test sources were unchanged between D2 branch point `9589cac` and D2 implementation `02f04e3`.
- **D3:** Both evaluators ran `tasks/archive/verify-se2-d3-equivalence.py` at the final revision: **PASS**, 54/54 baseline items matched, 19 added `pub(super)` tokens, 0 qualified-path adjustments; D2 script still passes independently (93/93). Root header/module docs byte-identical; `transport/tests.rs` byte-identical (SHA-256 `c592020a6e326c5617337c07d1e7136795bd54eaa114196c78ae585612bbbb10`); thresholds `SNAPSHOT_MIN_INTERVAL = 100 ms` and `SNAPSHOT_MIN_NEW_BYTES = 4096` intact in `executor.rs`.

## Preserved ownership and effective visibility boundaries

- **D2:** All 108 added `pub(super)` tokens restore access inside the `windows` module tree after private items moved into sibling modules; they are private to the `windows` tree, not broader visibility. No existing `pub`/`pub(crate)` declaration was widened, narrowed or moved outside the Windows module. All 22 `WindowsLease` fields are `pub(super)` while the struct remains `pub(crate)`, matching baseline. Mutable field access remains confined to the same module tree; no new ownership mutation path was introduced. Acquisition guards, `PublishedProcess` (including `emergency_cleanup_and_finalize` and `Drop`), lease/backend cleanup items, lock scopes, `catch_unwind` boundaries and the process-lifetime registry anchor (`static CORE: OnceLock<CustodyRegistry<WindowsBackend>>` in `registry.rs`) are matched baseline items.
- **D3:** All 19 `pub(super)` tokens are within the private transport submodule tree; no baseline `pub`/`pub(crate)` was widened, narrowed or moved. `ProgressMailbox` and `WindowsShellExecutor` ownership, `Drop`, lock scope, single-slot replacement, publication and unwind cleanup remain together in `executor.rs`; other fields stay private. Child modules `resolution`, `encoding` and `executor` are private.
- **D1:** Test extraction visibility changes are test-only; unconditional `custody::test_seams` and `unix::test_seams` remain in place; no production visibility was widened to accommodate extraction.

## Preserved public and crate-visible interfaces

- D3 public transport surface preserved: `PreparedShellEnv`, `SNAPSHOT_MIN_INTERVAL`, `SNAPSHOT_MIN_NEW_BYTES`, `ShellSelection`, `WINDOWS_COMMAND_LINE_MAX_UTF16`, `WINDOWS_ENV_BLOCK_MAX_UTF16`, `WindowsShellExecutor`, `prepare_shell_and_env`, `resolve_windows_shell`; `ResourceState`/`ResourceStatus` re-export preserved.
- D3 crate-visible surface preserved: `GIT_BASH_COMMAND_ENV`, `GIT_BASH_RUNNER`, `build_windows_environment_block`, `execute_prepared`, `spec_from_prepared`, `validate_prepared_env`.
- `exec::windows_shell` and `exec::WindowsShellExecutor` re-export paths in unchanged `exec/mod.rs` remain available; transport root re-exports preserve every existing path. The single `#[allow(unused_imports)]` is scoped only to the crate-visible re-export group whose paths are consumed only by unchanged transport tests; it masks no defect.
- D1/D2 preserved public APIs and module paths; no dependency, binding, abstraction or behavior changes.

## Test inventory preservation

- Windows implementation-reported library inventory is 569 tests before and after (569/569 identical across D1, D2 and D3). D1 changed only module paths for 99 tests (36 custody + 63 Windows inline), with all test function names preserved and the exact old→new mapping recorded in `tasks/archive/refactor-se2-d1-test-separation-1221-1458.md`. D2 preserved 569 names and 150 `exec::windows::` names; D3 preserved 569 names, 150 `exec::windows::` names and 11 `exec::windows::transport::` names exactly against D2.
- Linux independent inventory at baseline `d41ea63` and final `a24c9c5` is 450 test names both; Ether's sorted diff is exactly 36 removed + 36 added names, all in `exec::custody::tests::` from the documented D1 custody grouping paths, with no other inventory change.
- `ai/src/exec/windows/transport/tests.rs` is byte-identical before/after D3 (SHA-256 above).
- `warmed_mixed_resource_stability` remains present and unchanged for normal final CI; it was intentionally skipped only in repeated local broad runs per the approved policy and is not excluded by the dispatched CI workflow.

## Linux independent verification results

- Hana at `a24c9c5`: Linux library inventory 450; `cargo test --lib exec::` 96/96 passed; `se1_shell` 44/44 passed; `cargo check --all-targets` passed with 12 warning lines, all the pre-existing `se1_shell` unused-`Result` set.
- Ether at `a24c9c5`: `cargo test --manifest-path ai/Cargo.toml --lib --test se1_shell` exited 0 with library 450 passed / 0 failed and `se1_shell` 44 passed / 0 failed. Baseline-vs-final Linux warning sets are identical: 2 pre-existing custody test-support dead-code warnings in lib-test and 8 pre-existing `se1_shell` unused-`Result` warnings; no new Linux warnings.
- Implementation-reported native ext4 WSL verification in the D1–D3 archives (not independent evaluator runs) also records all-target checks passing and shared-code counts exec 11, custody 36, Unix 22, `se1_shell` 44, `se2b3_windows` 0 at the relevant boundaries.

## Implementation-reported native Windows verification

No independent evaluator executed on a Windows host; both reports label the following as implementation-reported from the D1–D3 archives:

- D1 boundary: broad `exec::windows::` 149 passed (excluding `warmed_mixed_resource_stability` locally), custody 36, exec 11, `se1_shell` 46, `se2b3_windows` 4; all-target check passed; self-spawn helper/body checks passed; Windows library inventory 569 preserved.
- D2 boundary: broad `exec::windows::` 149 passed (`warmed_mixed_resource_stability` skipped locally), custody 36, `se1_shell` 46, `se2b3_windows` 4; Windows all-target check passed; inventory 569 unchanged; equivalence PASS.
- D3 boundary: targeted transport tests 11 passed; all-target check passed; broad `exec::windows::` 149 passed (`warmed_mixed_resource_stability` skipped locally), custody 36, `se1_shell` 46, `se2b3_windows` 4; inventory 569 and `exec::windows::` 150 names exactly matched D2; D3/D2 equivalence PASS.

## D2 unused-import warning discrepancy and non-blocking resolution

D2's record summarized its all-target check as existing `se1_shell` warnings only / no warnings in moved Windows code, whereas D3's record listed pre-existing `windows.rs` unused test imports (`Path`/`PathBuf`/`std::ptr`) among check warnings. `windows.rs` is byte-identical between D2 tip `9e65ecd` and D3 tip `a24c9c5`; those `#[cfg(test)]` imports are D2-introduced root wiring kept for test glob resolution and are unused because child modules import their own names. Therefore D3 introduced no warning; the difference is D2 reporting precision. Resolution: non-blocking record-wording nit with no behavior or visibility effect, removable in a later cleanup; this closeout records the root-wiring test-import warnings explicitly so D2/D3 records read consistently.

## Equivalence-script multiline-attribute parsing limitation

Both equivalence scripts use a hand-rolled top-level item splitter that assumes single-line attributes and working-tree destination files. It cannot parse files with multi-line attributes (Ether observed it raising on `ai/src/exec/mod.rs` at `d41ea63` for multi-line `#[derive(...)]`). It is sound for its targeted files (`windows.rs`, the D2 modules and D3 transport modules use single-line attributes) and is not a general Rust parser. Additional assessed limitations: normalization removes `pub(super) ` text anywhere in an item (in principle also inside a literal/comment, though the baseline contains no such literal and independent byte/token checks cover it), and imports are excluded from matching and enumerated/reviewed separately. These limitations are recorded for future script reuse; no script improvement was made in this dispatch task.

## Dispatched final verification

Dispatched against `refactor/se2-d3-windows-transport` using normal workflow configuration and full test selection; no `warmed_mixed_resource_stability` exclusion, no release publication or release tag. One post-dispatch listing confirmed exact headSha for both; no repeated polling or waiting.

| Workflow | File / configuration | Run ID | URL | headSha | Initial status |
|---|---|---:|---|---|---|
| `test` | `.github/workflows/test.yml`, `scope=full` (full 12-job cross-platform matrix) | `50762451282` | https://github.com/black-ether/gev/actions/runs/50762451282 | `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` | attempt 1 `failure`; attempt 2 `success` |
| `release packaging` | `.github/workflows/release.yml`, `channel=dev` (normal packaging workflow dispatch) | `50762457013` | https://github.com/black-ether/gev/actions/runs/50762457013 | `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` | attempt 1 `success` |

The evaluated branch tip remained `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` during dispatch and through both final runs; no merge occurred before the workflows passed.

## Final CI and packaging results

- **Full test CI `50762451282`:** `completed` / `success` on **attempt 2** at exact headSha `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` (all 12 jobs passed, including normal coverage of `warmed_mixed_resource_stability`; `unix-dev` remains skipped in the full-matrix configuration).
- **Release packaging `50762457013`:** `completed` / `success` on attempt 1 at exact headSha `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` (`publish` skipped; no release published and no tag created).

### Initial CI failures and successful rerun

Attempt 1 of test CI run `50762451282` failed on two platform jobs; both job logs were verified by job ID. The workflow was rerun (attempt 2) with no source changes and the same headSha `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c`; all jobs passed.

- **Windows (`test (windows-latest)`, attempt 1 job `156644957995`):** failed
  `exec::windows::tests::transport::native_transport_supervisor_integration_pre_spawn_and_repeated_runs`
  at `ai/src/exec/windows/tests/transport.rs:1084:9` with
  `assertion failed: result.stream.as_ref().is_some_and(|s| s.complete)`
  (incomplete stream report); library result `568 passed; 1 failed`. Attempt 2 job `156658407652` passed the same test and `569 passed; 0 failed`.
- **macOS (`test (macos-15)`, attempt 1 job `156644957815`):** failed
  `daemon_concurrent_starts_report_success_once`
  at `cli/tests/cli_pipes.rs:4478:41`, from the capture-pipe EOF watchdog at
  `cli/tests/cli_pipes.rs:4081:23`
  (`captured stdout never reached EOF within 10s: a detached child inherited the write end of this capture pipe`); result `65 passed; 1 failed`. Attempt 2 job `156658407901` passed the same test and `66 passed; 0 failed`.

Classification: **suspected intermittent failures**. Neither initial failure was reproduced or root-caused, and these reruns do not establish a resolved defect or prove an underlying cause; no code, test, workflow or fixture change accompanied the rerun.

## Final decomposition acceptance

D1–D3 combined decomposition at `a24c9c5fac2b5292218a38d62ec83d36ab7bdb2c` is **accepted**: both independent evaluations returned ACCEPT (E1–E5 PASS), both required final workflows succeeded at the exact revision, and the accepted revision was fast-forward consolidated into `shell-execution` without squashing or rewriting accepted commits. Post-acceptance repository edits are documentation-only (`MAP.md` current-architecture update and archived acceptance/task records).

## Deferred decomposition scope

Original Slices 6–8 remain deferred and were not implemented or evaluated as part of D1–D3:

- Deferred A — shared custody production decomposition (original Slice 6).
- Deferred B — Unix production decomposition (original Slice 7).
- Deferred C — public execution contract decomposition (original Slice 8).

No host integration or SE3 implementation is included.

## Outstanding host safety gates

Production hosts remain disabled and no host attaches a `ShellExecutor`; host enablement is separately authorized and remains gated on:

- host-appropriate system-resource protection and lifecycle integration (custody capacity bounds authorized ownership, not total system-resource consumption; execution concurrency, memory pressure, process growth, disk exhaustion and resource-sensitive admission remain separate host obligations);
- host-wide reverse-inheritance protection on Windows across all launchers;
- verification of console-creation behaviour for GUI/console parents;
- preserving the process-terminal Windows registry shutdown and retained-resource visibility/diagnostics obligations through any host lifecycle integration.
