# feat — SE2-H4a resource measurement and admission

## Report

- **Outcome:** Done. Implemented Windows exact system-commit measurement, checked page arithmetic, one internal candidate sizing policy, and fail-closed admission before custody reservation/process creation. Kept H4b operating-system job limits separate. Added focused native tests and ran affected Windows/CLI regression suites; archived, commit/push pending as the closing checkpoint on `feat/se2-host-safety`.
- **What changed:**
  - `ai/src/exec/windows/resources.rs` (new): private `SystemCommitSnapshot` from exact `GetPerformanceInfo` page counters with checked conversion/subtraction; `WindowsResourcePolicy` single candidate internal value (no profile/config surface); pure sizing/admission (`measure_and_admit`) naming measured headroom and floor; candidate ceiling = half available commit optionally capped, no lower clamp; fail-closed on query failure, invalid page size/counters, overflow, invalid policy, below-floor or unusable ceiling. It distinguishes measured advisory snapshot, existing custody reserved capacity, and H4b OS-enforced limits.
  - `ai/src/exec/windows/native.rs`: typed `query_system_commit` wrapper preserving Win32 errors and returning exact `CommitTotal`/`CommitLimit`/`PageSize` counters.
  - `ai/src/exec/windows/supervision.rs`: shared `execute_with_output_using_policy` measures and applies admission once after existing path/command/env validation and cancellation/deadline checks, before `reserve_pre_creation`, Job Object setup or process creation. Refusal returns existing `SpawnFailed` with `CleanupStatus::Complete`, no custody id/charge/job/process.
  - `ai/src/exec/windows/transport/executor.rs`: `WindowsShellExecutor` owns the single internal `WindowsResourcePolicy` and passes it through prepared execution; `execute_prepared` and direct supervisor tests use the same configured policy.
  - `ai/src/exec/windows/test_seams.rs`: test-only measurement call counter, failure/snapshot/policy overrides, reset with existing fixture state.
  - `ai/src/exec/windows/tests/resources.rs` (new, 10 tests): pure snapshot/policy boundaries (below floor, exact floor, capped/uncapped same snapshot, no lower clamp, zero/invalid/overflow, query failure); admission ordering/precedence/single-measurement/no-charge; concurrent executions with outstanding custody; release on completion/cancellation/spawn failure; unresolved cleanup retained then reclaimed without re-measurement; native candidate-default measurement evidence.
  - `ai/Cargo.toml`: enabled existing pinned `windows-sys` feature `Win32_System_ProcessStatus` for `GetPerformanceInfo`; no new dependency.
  - `MAP.md`: recorded `resources.rs` and the measurement/admission boundary, candidate unapproved policy inputs, unchanged custody capacity, no conhost exemption, and H4b limits still separate.
- **Accounting boundaries:** Measured usage is one advisory exact system-commit snapshot before reservation, not reserved machine capacity. Reserved capacity remains the existing 64-charge custody ownership accounting, unchanged and not a consumption bound. Enforced OS limits remain absent in H4a (H4b adds per-job active-process and job-memory flags/values to the lease). Hidden-console `conhost.exe` remains a real job member and is not exempted.
- **Unresolved policy decisions:** Final production values require owner approval: ActiveProcessLimit 256, admission floor 1 GiB available commit, job ceiling 50% of available commit, and whether to include the optional 16 GiB cap. H4a uses the plan's candidate values (cap `Some(16 GiB)`) only as internal verification inputs; host enablement remains blocked pending approval. No new limits/defaults were invented.
- **Verification (native Windows x86_64 MSVC host):**
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::resources -- --nocapture`: **10 passed, 0 failed**. Sample candidate-default snapshot: `page_size=4096 commit_total_bytes=18544062464 commit_limit_bytes=53580558336 available_commit_bytes=35036495872 candidate_floor=1073741824 candidate_cap=Some(17179869184) sized=Ok(SizedResourceLimits { active_process_limit: 256, job_commit_limit: 17179869184 })`.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows`: **173 passed, 0 failed** (includes new 10 and existing ownership/prelaunch/supervision/emergency/joint/console/launcher/transport/reader/stability suites).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console::production_executor_h2b_git_bash_and_powershell7_regression -- --exact --nocapture`: **1 passed**; hidden console observed Bash count=4 / PowerShell7 count=2, `window=none`, `cp=65001/65001`; admission preserved hidden-console compatibility with no conhost exemption.
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1`: **25 passed, 0 failed**.
  - `cargo test --manifest-path ai/Cargo.toml --test se2b3_windows`: **4 passed, 0 failed**.
  - `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: **46 passed, 0 failed**.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: **6 passed, 0 failed** (filtered bin target).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: **49 passed, 0 failed**.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: **26 passed, 0 failed**.
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`, `cargo check --manifest-path cli/Cargo.toml --all-targets`, `cargo check --manifest-path tui/Cargo.toml --all-targets`: passed; only the two pre-existing unused-import warnings in `ai/src/exec/windows.rs` plus pre-existing `se1_shell` unused-Result warnings.
  - `git diff --check`: clean.
  - **Not executed / accounted:** Full cross-platform CI was not dispatched (prohibited). Unix/macOS integration and probe targets (`se2a1_unix*`, `se2a2_unix`, `se2a3_unix`, `se2h2_unix`, `se2h3a_macos_probes`, `se2h3b_linux`, `se2h3b_macos`) are not executable on native Windows and were not modified. Other `gev-ai` lib tests outside the `exec::windows`/`launch::windows` filters and other integration targets were not run; `gev-cli` bin was run only with the `rrg` filter (163 filtered), and other CLI integration targets were not run; `gev-editor` and `rrg` test suites were not run (`cli`/`tui` were compilation-checked all-targets, `rrg` untouched).
- **Left over:** H4b OS enforcement not begun (no lease limit flags/values or `SetInformationJobObject` changes). Final policy values remain unapproved; host attachment/lifecycle remains SE3. No full CI, merge, H1–H3 reopen, or Unix changes.

- **Agent:** pi (DeepSeek-V4.1-Flash-1214)
- **Started:** 2026-12-22 13:23:29 +0800
- **Completed:** 2026-12-22 13:35:37 +0800
- **Branch:** `feat/se2-host-safety`
- **Starting revision:** `613b70b`

## Requirements checklist

- [x] Read MAP, host-safety plan, authoritative resource requirements, H2/H3 records and current Windows implementation.
- [x] Implement exact Windows system-commit measurement with typed Win32 error preservation and checked page arithmetic.
- [x] Implement pure sizing policy for candidate admission floor and capped/uncapped job-memory ceiling without inventing approved defaults or a lower clamp.
- [x] Insert measurement and admission before reservation/process creation while preserving cancellation and validation precedence and single measurement.
- [x] Preserve custody capacity, independent Session admission, retained ownership, unresolved cleanup, and release behavior on completion/cancellation/spawn failure.
- [x] Keep H4b OS enforcement separate; make no conhost exemption.
- [x] Add focused native tests for pure policy, admission ordering/failure, measurement count, concurrency/outstanding custody, release paths and candidate-measurement evidence.
- [x] Run focused native Windows verification and affected regression suites; account for every target.
- [x] Update MAP for the new resource module/admission boundary; archive task record, commit and push; stop for review.

## Original prompt (verbatim)

```text
# SE2-H4a — Resource measurement and admission

Follow Flowork.

Branch: `feat/se2-host-safety`
Starting revision: `613b70b`

H1–H3 are accepted at the checkpoint level. H3b-M-R3 native verification is green.

Read the current MAP, host-safety plan, authoritative resource-protection requirements and relevant H2/H3 implementation records.

Implement H4a according to the accepted host-safety plan.

Pay particular attention to:

- Resource measurement and accounting boundaries.
- Admission decisions before process creation.
- Concurrent execution and outstanding custody.
- Resource release after completion, cancellation, spawn failure and unresolved cleanup.
- Windows hidden-console infrastructure, including transient conhost job membership established during H2.
- Explicit distinction between measured resource usage, reserved capacity and enforced operating-system limits.

Do not invent new resource limits or policy defaults where the accepted specification is silent. Identify unresolved policy decisions before implementing them.

Preserve existing executor, custody, transport and descriptor-inheritance guarantees.

Keep H4b operating-system enforcement separate.

Run focused native Windows verification and affected regression suites. Account explicitly for test targets that did not execute.

Do not dispatch full cross-platform CI, begin H4b, merge branches or reopen accepted H1–H3 work.

Target active execution time: 10–15 minutes. If the accepted specification leaves a substantial architectural decision unresolved, stop and report it rather than expanding the implementation.

Archive, commit, push and stop for review.
```
