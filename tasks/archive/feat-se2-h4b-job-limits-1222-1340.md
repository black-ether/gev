# feat — SE2-H4b Windows Job Object resource enforcement

## Report

- **Outcome:** Done. Implemented Windows Job Object enforcement of the exact H4a-sized active-process and aggregate job-commit limits beside `KILL_ON_JOB_CLOSE`, before process creation/assignment/resume; installation failure fails closed through the existing cleanup/custody paths, retained leases keep the limits, and hidden-console infrastructure remains an ordinary job member with no exemption. Added focused native coverage and ran affected Windows/CLI regression suites. No runtime configuration, shared cross-job commit accounting, new dependency, host enablement, H4c work, full CI or merge.
- **What changed:**
  - `ai/src/exec/windows/native.rs`: added typed `set_job_extended_limits` and `query_job_extended_limits` wrappers preserving Win32 errors.
  - `ai/src/exec/windows/lease.rs`: `install_private_job` now consumes the exact H4a `SizedResourceLimits`; the single extended-limit call sets `KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY`, `ActiveProcessLimit`, and `JobMemoryLimit`. Oversized platform conversion fails closed before installation. Existing test-only job factory now uses `create_private_job_with_limits`.
  - `ai/src/exec/windows/supervision.rs`: passes `admitted_resources.limits` from the one `measure_and_admit` result directly into job setup; no second measurement or recalculation. Existing setup/failure cleanup, reservation rollback, assignment, cancellation, termination and settlement ordering remain unchanged.
  - `ai/src/exec/windows/tests/job_limits.rs` (new, 5 tests): exact installed flags/values; installation before assignment/resume with command unexecuted and single measurement; installation failure with complete cleanup, no job/process/custody charge and exact close accounting; retained custody still exposing installed limits until disposal; hidden-console helper completion with limits installed.
  - `ai/src/exec/windows/tests/mod.rs`: registered `job_limits`.
  - `ai/src/exec/windows.rs`, `ai/src/exec/windows/resources.rs`, `ai/src/exec/windows/transport/executor.rs`, `MAP.md`: updated module/boundary descriptions, candidate policy status, per-execution ceiling boundary, no-conhost-exemption statement and remaining host enablement gates.
- **Accounting boundaries:** Limits use the existing candidate verification inputs (active-process 256, 1 GiB available-commit floor, 50% of measured available commit, 16 GiB cap, no lower clamp) and remain unapproved pending explicit owner approval. The job ceiling applies per execution and does not reserve or sum commit across jobs. Custody capacity, retained-ownership behavior and independent-Session admission are unchanged; no runtime monitoring, outcome relabeling, schema change, shared commit budget or configuration surface was added. Hidden-console `conhost.exe` is not exempted from job accounting.
- **Verification (native Windows x86_64 MSVC host):**
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::job_limits -- --nocapture`: **5 passed, 0 failed**.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows -- --nocapture`: **178 passed, 0 failed** (includes new 5 and H4a 10 resource tests, ownership/prelaunch/supervision/emergency/joint/registered/stability/console/launcher/transport/reader suites).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console::production_executor_h2b_git_bash_and_powershell7_regression -- --exact --nocapture`: **1 passed**; hidden console observed Bash count=4 / PowerShell7 count=2, `window=none`, `cp=65001/65001`, with limits installed.
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows`: **25 passed, 0 failed**.
  - `cargo test --manifest-path ai/Cargo.toml --test se2b3_windows`: **4 passed, 0 failed**.
  - `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: **46 passed, 0 failed**.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: **6 passed, 0 failed** (163 filtered).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: **49 passed, 0 failed**.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: **26 passed, 0 failed**.
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`, `cargo check --manifest-path cli/Cargo.toml --all-targets`, `cargo check --manifest-path tui/Cargo.toml --all-targets`: passed; only the pre-existing unused-import warnings in `ai/src/exec/windows.rs` and pre-existing `se1_shell` unused-Result warnings.
  - `git diff --check`: clean.
  - **Not executed / accounted:** Full cross-platform CI was not dispatched (prohibited). Unix/macOS integration and probe targets (`se2a1_unix*`, `se2a2_unix`, `se2a3_unix`, `se2h2_unix`, `se2h3a_macos_probes`, `se2h3b_linux`, `se2h3b_macos`) are not executable on native Windows and were not modified. Other `gev-ai` lib tests outside the `exec::windows` and `launch::windows` filters were not run. The `gev-cli` bin was run only with the `rrg` filter; other CLI integration targets were not run. `gev-editor` and `rrg` test suites were not run (`cli`/`tui` were compilation-checked all-targets, `ai` all-targets checked, `rrg` untouched). H4c broader resource-exhaustion and representative workload experiments were deliberately not run.
- **Left over:** H4c process/commit-exhaustion enforcement fixtures and representative workload experiments; explicit owner approval of the candidate policy values; host enablement/lifecycle integration remains SE3. No shared commit-budget accounting, runtime configuration, new dependencies, host enablement, full CI, or merge.

- **Agent:** pi (DeepSeek-V4.1-Flash-1214)
- **Started:** 2026-12-22 13:40:15 +0800
- **Completed:** 2026-12-22 13:47:35 +0800
- **Branch:** `feat/se2-host-safety`
- **Starting revision:** `5007eef`

## Requirements checklist

- [x] Read current MAP, accepted host-safety implementation plan, resource-lifecycle specification and H4a implementation record.
- [x] Apply admitted active-process and aggregate job-commit limits to the per-execution Job Object using exact H4a sized limits without remeasurement.
- [x] Preserve KILL_ON_JOB_CLOSE and existing custody guarantees.
- [x] Install limits before the command can execute; fail closed on installation failure with unchanged cleanup/custody accounting.
- [x] Preserve process assignment, cancellation, termination and cleanup semantics; count hidden-console conhost processes as ordinary job members.
- [x] Use candidate policy values only as unapproved verification inputs; add no runtime configuration or new dependencies.
- [x] Add focused native Windows tests for installed flags/values, ordering, installation failure/cleanup, existing custody/lifecycle behavior and hidden-console compatibility.
- [x] Run focused native Windows tests and affected regression suites; report unexecuted targets explicitly.
- [x] Update MAP boundary notes; archive task record, commit, push and stop for review.

## Original prompt (verbatim)

```text
# SE2-H4b — Windows Job Object resource enforcement

Follow Flowork.

Branch: `feat/se2-host-safety`
Starting checkpoint: `5007eef`

H4a is accepted. Its resource measurement, sizing, admission and custody boundaries conform to the authoritative specification.

Read the current MAP, accepted host-safety implementation plan, resource-lifecycle specification and H4a implementation record.

## Implementation

Implement H4b according to the accepted plan.

- Apply the admitted active-process and aggregate job-commit limits to the per-execution Job Object.
- Preserve KILL_ON_JOB_CLOSE and existing custody guarantees.
- Use the exact sized resource limits produced by H4a. Do not independently remeasure or recalculate them.
- Establish resource limits before the command can execute.
- Fail closed if limit installation fails.
- Preserve cleanup and custody accounting across every affected failure path.
- Count hidden-console conhost processes as ordinary job members.
- Preserve existing process assignment, cancellation, termination and cleanup semantics.

Use the existing candidate policy:

- Active process limit: 256.
- Available system commit admission floor: 1 GiB.
- Job commit ceiling: 50% of measured available commit.
- Absolute cap: 16 GiB.
- No lower clamp.

These remain candidate verification inputs until explicit owner approval.

## Verification

Run focused native Windows tests covering:

- Exact installed Job Object flags and values.
- Resource-limit installation ordering.
- Installation failure and cleanup.
- Preservation of existing custody and lifecycle behavior.
- Hidden-console compatibility.

Run affected regression suites and report unexecuted targets explicitly.

Keep broader resource-exhaustion and representative workload experiments for H4c.

## Boundaries

No shared commit-budget accounting, runtime configuration, new dependencies, host enablement, H4c implementation, full cross-platform CI or merge.

Target active implementation time: 10–25 minutes.

Archive, commit, push and stop for review.
```
