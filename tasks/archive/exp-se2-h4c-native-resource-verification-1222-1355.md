# exp — SE2-H4c native resource protection verification

## Report

- **Outcome:** Done. Native Windows verification of active-process and aggregate job-commit enforcement, hidden-console accounting, Git Bash/PowerShell 7 paths, lifecycle behavior across limit encounters, and representative candidate-policy workloads. No production policy, runtime configuration, shared commit accounting, dependency, host enablement or SE3 change was made. No production code defect required correction; two native OS measurement/enforcement behaviors are recorded below as evidence and policy considerations.
- **What changed:**
  - `ai/src/exec/windows/tests/resource_verification.rs` (new, 7 tests): bounded H4c fixtures using existing internal test seams, native job sampling (`ActiveProcesses`, process-image membership, `PeakJobMemoryUsed`, `PeakProcessMemoryUsed`), production `execute_prepared` shell paths, lifecycle checks and representative candidate-policy workloads.
  - `ai/src/exec/windows/tests/support.rs`: added bounded helper modes `process_spawn`, `nested_limit`, `memory_alloc`, `memory_parent`, `console_hold` (VirtualAlloc commit/touch/free, explicit spawn/assign/error reporting, fixed hold/exit bounds).
  - `ai/src/exec/windows/tests/mod.rs`: registered `resource_verification`.
  - No production source, policy constant, configuration key, public API or dependency changed.
- **How / measured evidence:**
  - Host: native Windows x86_64 MSVC, Rust 1.100.0; Git Bash (`bash`) and PowerShell 7 (`pwsh`) resolved through the production transport.
  - **A. Controlled enforcement (small seams):**
    - Active-process limit 3 with hidden console: leader + 2 created children = 3 user-created processes accepted; 3rd child creation failed inside the tree with raw Win32 error **1816** (`ERROR_NOT_ENOUGH_QUOTA`); helper `SPAWN_TOTAL ok=2 fail=1`; peak observed `ActiveProcesses=4` (leader + 2 children + `conhost.exe`). No-limit control limit 64: all 3 children succeeded, peak active 5 (leader + 3 children + `conhost.exe`).
    - Nested job: ancestor limit 4; inner job created and 3 children joined it (`assigned=3`), 4th spawn failed 1816 (`spawned=3 spawn_fail=1`), peak active 5 with conhost present. Inner job did not escape the ancestor cap.
    - Commit enforcement: synthetic available 192 MiB → **96 MiB** job ceiling. Two concurrent 72 MiB children (each below the ceiling): first committed 72 MiB and exited 0; second `VirtualAlloc` failed **1455** (`ERROR_COMMITMENT_LIMIT`) and exited 17. Aggregate control (two 32 MiB children) both exited 0. Single-process synthetic available 96 MiB → **48 MiB** ceiling: 64 MiB request failed 1455/exit 17; two 8 MiB requests succeeded (16 MiB committed)/exit 0.
    - Hidden-console accounting standalone: limit 16, ceiling 64 MiB; helper observed `window=none`, `console_process_count=1`, `open_conout=ok:ft=2`; job peak `ActiveProcesses=2` (helper + conhost), peak job commit 1,708,032 bytes. Conhost is an ordinary job member in active-process and commit accounting, with no exemption.
    - Shell paths: limit 5 → Git Bash `ok=1 fail=3` with raw 1816 (3 bash processes + helper + 1 child = 5 user processes, conhost extra → peak active 6); PowerShell 7 `ok=3 fail=1` with raw 1816 (pwsh + helper + 3 children = 5, conhost → peak active 6). Commit ceiling 512 MiB on both paths: 640 MiB request failed 1455/exit 17; 16 MiB control exited 0 (peak job commit 31,973,376 Git Bash / 42,696,704 PowerShell 7).
    - **Config query vs enforcement:** H4b tests/queries verify exact installed flags/values (`KILL_ON_JOB_CLOSE | ACTIVE_PROCESS | JOB_MEMORY`, `ActiveProcessLimit`, `JobMemoryLimit`); these H4c runs prove actual OS refusal from child-side errors **1816** and **1455** and truthful child exit/result behavior.
    - **Native behavior findings (no production correction applied):**
      1. `ActiveProcessLimit` stopped user-created processes at the configured count, but the system-created hidden `conhost.exe` still joined the job and was counted in `ActiveProcesses`, so observed membership reached **limit + 1** (limit 3 → peak 4; limit 4 nested → peak 5; shell limit 5 → peak 6). This differs from the plan's literal F1 sampling expectation (`never exceeds three`). The executor installs the limit correctly and does not exempt conhost; the +1 is OS-managed hidden-console behavior. Policy consideration: if strict total job membership ≤256 is required, set candidate `ActiveProcessLimit` to 255; otherwise 256 bounds user-created processes with one additional hidden-console host member.
      2. Native `PeakJobMemoryUsed` / `PeakProcessMemoryUsed` are **not bounded by `JobMemoryLimit` on denied allocations**: a denied 64 MiB request under a 48 MiB ceiling recorded peak ~65.8 MiB; aggregate first 72 MiB success + denied second 72 MiB recorded peak 154,214,400 > 96 MiB ceiling. Successful runs match committed aggregate + baseline (64 MiB control peak 70,164,480; 16 MiB control peak 18,513,920). Enforcement evidence is the allocation failure/exit outcome, not the peak field alone; do not use `PeakJobMemoryUsed` as a clean post-refusal usage bound without accounting for attempted allocations.
  - **B. Lifecycle verification:**
    - Limit encounter output/result: Git Bash 128 MiB request under 96 MiB ceiling produced `ALLOC_FAIL ... error=1455`, `ALLOC_TOTAL ok=0 committed_bytes=0`, leader `Exited(17)`, cleanup `Complete`, stream complete/EOF, no custody token, `Reclaimed`, charge released. No relabeling/new outcome classification. Subsequent 8 MiB dispatch on the same executor/registry: `Exited(0)`, `ALLOC_TOTAL ok=1`, cleanup `Complete`/`Reclaimed`, exactly 2 measurements total (one per dispatch).
    - Normal completion: all controls/workloads below limits completed `Exited(0)` with `CleanupStatus::Complete`, `Reclaimed`, no charge.
    - Timeout: live leader + contained descendant under small limits (active 8, ceiling 64 MiB) → `TimedOut`, cleanup `Complete`/`Reclaimed`, both leader and descendant signaled, elapsed 909 ms.
    - Cancellation: after marker-confirmed startup of the same tree → `Cancelled`, cleanup `Complete`/`Reclaimed`, both leader and descendant signaled, elapsed 77 ms.
    - Unresolved cleanup: allocation-failure run (`Exited(17)`) with forced job-accounting query failure → `CleanupStatus::Failed(Unresolved)`, custody token retained, charged row, phase `Cleaning`; retained job queried with exact installed flags, `ActiveProcessLimit=9`, `JobMemoryLimit=16,777,216`. After clearing the failure seam, reclaimer reached `Reclaimed`, charge released on acknowledgment. Subsequent 4 MiB execution succeeded `Exited(0)`/`Complete` with one fresh measurement.
  - **C. Candidate policy representative workloads:**
    - Machine snapshot (latest run): page size 4096; `CommitTotal=18,717,470,720`, `CommitLimit=53,580,558,336`, available commit `34,863,087,616` bytes (~32.47 GiB). Candidate admission floor 1 GiB passed; 50% available = 17,431,543,808 bytes, capped to **16 GiB** = `17,179,869,184`; admitted active-process limit **256**. Cap binds on this host.
    - Measured workloads (production executor, candidate policy unmodified):

      | Workload | Elapsed | Peak job active | Peak job commit (bytes) | Admitted limits | Outcome / cleanup / failures |
      |---|---:|---:|---:|---|---|
      | Ordinary Git Bash (`printf` + 250 ms sleep) | 372 ms | 5 | 19,116,032 | 256 / 16 GiB | Exited(0), Complete, none |
      | Ordinary PowerShell 7 (stdout + 250 ms sleep) | 748 ms | 2 | 30,101,504 | 256 / 16 GiB | Exited(0), Complete, none |
      | Parallel process creation (16 concurrent helper children, 500 ms hold) | 681 ms | 21 | 25,784,320 | 256 / 16 GiB | Exited(0), Complete, `SPAWN_TOTAL ok=16 fail=0` |
      | Test execution (existing built test binary, exact 1 test + 300 ms tail) | 478 ms | 5 | 19,111,936 | 256 / 16 GiB | Exited(0), Complete, 1 passed, none |
      | Moderate memory workload (8 × 32 MiB = 256 MiB touched, 400 ms hold, freed) | 513 ms | 5 | 284,127,232 | 256 / 16 GiB | Exited(0), Complete, `ALLOC_TOTAL ok=8 committed_bytes=268435456` |

  - **Policy assessment (measured evidence distinguished from recommendation):**
    - Measured: on this native host no candidate-policy workload failed; maximum observed active membership was 21 (well below 256) and maximum observed peak commit was ~271 MiB (well below the 16 GiB cap). The 256 MiB moderate workload completed and freed cleanly.
    - Recommendation: candidate values appear suitable for initial embedded-host use on this host, with the +1 hidden-console membership caveat above. Decide whether strict total membership ≤256 is required (consider 255) or whether 256 user-created processes + hidden console host is acceptable. The 16 GiB cap binds when available commit exceeds ~32 GiB; at the 1 GiB admission floor the no-lower-clamp ceiling is 512 MiB, which still exceeds the observed 271 MiB workload but may truthfully fail heavier builds under low host headroom. Keep `PeakJobMemoryUsed` caveat for any future diagnostics. All candidate values remain unapproved inputs; host enablement and SE3 lifecycle remain separate.
- **Verification (native Windows x86_64 MSVC host):**
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::resource_verification`: **7 passed, 0 failed** (14.24 s, final revision).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows`: **185 passed, 0 failed** (70.27 s, final revision; includes existing 178 + new 7).
  - `cargo check --manifest-path ai/Cargo.toml --tests`: passed; only pre-existing warnings (`ai/src/exec/windows.rs` unused imports, existing `se1_shell` warnings).
  - `git diff --check`: clean.
  - Not run / accounted: full cross-platform CI (not authorized); Unix/macOS targets and non-Windows suites not executable on this host and untouched; other `gev-ai` suites outside `exec::windows`, `gev-cli`, `gev-editor`, `rrg` suites not run (production code untouched); no clean builds or expensive compilation benchmark (used existing built test artifact and bounded helper workloads).
- **Left over:** owner approval of the candidate policy values; decision on accepted hidden-console `ActiveProcesses` +1 behavior versus lowering active limit to 255; SE3 host lifecycle/attachment. No production defect found requiring a production correction; fixtures and this record only.

- **Agent:** pi (DeepSeek-V4.1-Flash-1214)
- **Started:** 2026-12-22 13:54:59 +0800
- **Completed:** 2026-12-22 14:11:01 +0800
- **Branch:** `feat/se2-host-safety`
- **Starting revision:** `7f60caa`

## Requirements checklist

- [x] Read accepted host-safety plan, resource-lifecycle specification and H4a/H4b records.
- [x] Record controlled native Windows enforcement experiments through existing internal test seams: active-process limit, aggregate job commit across multiple processes, excess-limit behavior, hidden-console accounting, Git Bash/PowerShell 7 execution paths; distinguish OS enforcement from configuration queries; bound all probes.
- [x] Verify executor lifecycle around limit encounters: output/result truthfulness, normal completion, cancellation, timeout, process-tree cleanup, custody release/retention under settlement rules, limits retained during unresolved cleanup, subsequent execution after settlement.
- [x] Evaluate candidate policy against bounded representative workloads (shell commands, parallel processes, test execution, moderate memory), recording peak job process count, peak job commit, admitted limits, elapsed time and observed failures; distinguish measurements from recommendations.
- [x] Assess candidate defaults for initial embedded-host use; no production policy/runtime config changes.
- [x] Commit required fixtures and verification report, push, stop for review.

## Original prompt (verbatim)

```text
# SE2-H4c — Native resource protection verification

Follow Flowork.

Branch: `feat/se2-host-safety`
Starting checkpoint: `7f60caa`

H4a and H4b are accepted at the checkpoint level.

Read the accepted host-safety plan, resource-lifecycle specification and H4a/H4b implementation records.

## A. Controlled enforcement experiments

Use small test-specific resource limits through existing internal test seams.

Verify on native Windows:

- Active-process limit enforcement.
- Aggregate job-commit enforcement across multiple child processes.
- Actual behavior when a process attempts to exceed either limit.
- Resource accounting for hidden-console infrastructure.
- Enforcement across supported Git Bash and PowerShell 7 execution paths.

Distinguish actual OS enforcement from successful configuration queries.

Do not exhaust machine-wide resources.

## B. Lifecycle verification

Verify executor behavior following resource-limit encounters:

- Output and execution-result reporting.
- Normal completion, cancellation and timeout.
- Process-tree cleanup.
- Custody release or retention according to established settlement rules.
- Resource limits remaining attached during unresolved cleanup.
- Subsequent execution after successful settlement.

Preserve existing lifecycle semantics. Do not introduce new outcome classifications without specification support.

## C. Representative workloads

Evaluate the candidate production policy against practical coding workloads.

Include bounded examples of:

- Ordinary shell commands.
- Parallel process creation.
- Compilation or test execution.
- A moderate memory-intensive workload.

Record measured peak job process count, peak job commit, admitted limits, elapsed time and observed failures where supported by native measurements.

Use existing build artifacts and bounded workloads. Avoid expensive clean builds solely for benchmarking.

Assess whether the candidate defaults are suitable for initial embedded-host use:

- Active-process limit: 256.
- Available system commit admission floor: 1 GiB.
- Job commit ceiling: 50% of available commit.
- Absolute cap: 16 GiB.
- No lower clamp.

Distinguish measured evidence from policy recommendations.

## Boundaries

Verification and research only, with focused test fixtures where necessary.

No production policy changes, runtime configuration, shared commit-budget accounting, new dependencies, host enablement, SE3 implementation or merge.

If a production defect is discovered, report the evidence and proposed correction before implementing it.

Target active execution time: 10–25 minutes. Bound every resource-intensive probe and ensure fixture cleanup.

Produce the verification report, commit any required test fixtures, push and stop for review.
```
