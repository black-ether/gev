# feat — SE2-H2b Windows Console Policy Implementation

## Report

- **Outcome:** not done — stopped at the H2b regression gate. The candidate `CREATE_NO_WINDOW` shell-executor flag changes existing cleanup semantics (normal process exit now invokes `TerminateJobObject` once), so the production flag changes and temporary H2b test additions were reverted. Awaiting review; H3 not begun.
- **What changed:** `tasks/archive/exp-se2-h2a-probes-1221-2139.md` now includes the 2026-12-21 owner desktop observations and H-E1 residual verification limitations. No production code changes retained (candidate edits to `ai/src/exec/windows/supervision.rs`, `cli/src/document.rs` and a temporary H2b regression test in `ai/src/exec/windows/tests/console.rs` were reverted after verification).
- **How:** Implemented the assigned candidate changes (`CREATE_NO_WINDOW` in the production Windows executor creation flags; `Console::Hidden` for Windows rrg outline; extension dispatch left on `Console::Parent`; daemon unchanged), with a temporary H2b production-executor regression test covering Git Bash and PowerShell 7. That combined native test passed, but the existing Windows executor regression suite failed deterministically under the candidate flag, so the stop condition was applied rather than adjusting cleanup or tests. Production files restored to baseline; only recorded evidence and this task record remain.
- **Verification (with candidate changes before revert):**
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console::production_executor_h2b -- --nocapture`: 1 passed, covering both Git Bash and PowerShell 7 normal exit, nonzero exit 7, output capture/EOF, timeout `CleanupStatus::Complete`, explicit cancellation after confirmed startup with `CleanupStatus::Complete`, descendant containment and registry settlement (`Disposed`, uncharged, no custody id), and hidden console behavior through the production executor (`GetConsoleWindow=none`, `CONIN$`/`CONOUT$` open, valid code pages, pipe stdio, stdin EOF, complete output; process count 4 Git Bash / 2 PowerShell 7).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows`: 161 passed, 2 failed — `exec::windows::tests::supervision::normal_process_exit_is_reclaimed_with_complete_cleanup` (expected `terminate_job_calls == 0`, observed `1`) and `exec::windows::tests::joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof` (same assertion at `joint.rs:589`). Both exact tests pass when the candidate creation flag is reverted, confirming the flag changes normal-exit cleanup/termination behavior.
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows`: 25 passed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: 6 passed.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: 49 passed.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: 26 passed on full rerun. One initial run failed transiently in `extension_launch_releases_the_registry_lock_while_the_child_is_running` with Windows access-denied moving the registration; the exact test then passed 3/3 isolated and the full suite passed on rerun.
  - `cargo check --manifest-path ai/Cargo.toml`, `cargo check --manifest-path cli/Cargo.toml`, `cargo check --manifest-path tui/Cargo.toml`: passed (only two pre-existing unused-import warnings in `ai/src/exec/windows.rs`).
  - `python3 scripts/check-windows-launchers.py`: passed, `reviewed=25 findings=49 path-test-only=24`.
  - `git diff --check`: clean after revert.
- **Recorded manual evidence:** Owner desktop observations for 2026-12-21 appended verbatim to the H2a archive (GUI Parent visible window vs Hidden no window, interactive Parent stdio `STDIN_LINE`/`STDERR_LINE`, interactive Ctrl+C including wrapper `KeyboardInterrupt`). H-E1 residual limitations recorded: physical Ctrl+Break unverified (keyboard lacks Break key; private-console self-delivery only) and separate ordinary conhost vs Windows Terminal verification not evidenced.
- **Left over:** H2b implementation not accepted/landed. Candidate hidden flag changes normal-exit cleanup behavior (extra `TerminateJobObject` on normal exit); review is needed to decide whether that is acceptable or how to proceed without violating cleanup semantics. The temporary combined native regression test was reverted with the production changes. The existing cli_delegate access-denied failure may be an intermittent Windows sharing issue. H-E1 remains missing physical Ctrl+Break and separate terminal-host evidence. No full CI, no merge.
- **Elapsed:** Started 2026-12-21 22:08 +0800; Completed 2026-12-21 22:16 +0800 (~8 minutes wall; implementation active run excluding builds/native verification ~4 minutes).

- **Agent:** pi (DeepSeek-V4.1-Flash-1214)
- **Started:** 2026-12-21 22:08 +0800
- **Completed:** 2026-12-21 22:16 +0800

## Original prompt (verbatim)

> before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else
>
> # SE2-H2b — Windows Console Policy Implementation
>
> Repository: `C:\Users\ncode\scripts\gev`
>
> Branch: `feat/se2-host-safety`
>
> Required starting revision:
> `caf87565952996b5a81a19bb1f244df7c71dbd91`
>
> H2a automated observations are accepted. Owner desktop observations support the candidate Hidden policy. This assignment authorizes H2b only.
>
> ## Required context
>
> Read:
>
> - `MAP.md`.
> - Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md`.
> "C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
> - `tasks/archive/exp-se2-h2a-probes-1221-2139.md`.
> - Existing H2a fixtures and Windows executor creation code.
>
> ## Owner desktop evidence
>
> Recorded on 2026-12-21 in an interactive Windows desktop session:
>
> - GUI parent with Parent policy produced a visible terminal window for the child's lifetime. Console window handle, code pages 65001, CONIN$/CONOUT$, process count 1, Ctrl+Break delivery and exit 0 were observed.
> - GUI parent with Hidden policy produced no visible window. All other reported console observations remained identical.
> - Interactive Parent echo returned STDIN_LINE and STDERR_LINE for typed input. All three standard handles were character devices in the shared console.
> - Interactive Ctrl+C reached the child. The Python wrapper also received KeyboardInterrupt, consistent with shared-console delivery.
> - Physical Ctrl+Break was unavailable because the keyboard has no Break key. Private-console self-delivery was verified separately.
>
> Append these observations to the H2a archive.
>
> Do not claim physical Ctrl+Break verification or separate conhost/Windows Terminal verification without supporting evidence. Record these as residual verification limitations for H-E1.
>
> ## Implementation
>
> 1. Add CREATE_NO_WINDOW to the existing Windows shell executor creation flags.
> 2. Change Windows rrg outline launching from Console::Parent to Console::Hidden.
> 3. Keep interactive extension dispatch on Console::Parent.
> 4. Leave daemon startup unchanged.
>
> Preserve the existing handle list, suspended creation, Job Object assignment, temporary handle closure, resume ordering, cancellation, ownership and cleanup semantics.
>
> Preserve rrg's separate stdout/stderr capture and concurrent draining.
>
> ## Mandatory native regression verification
>
> H2a verified hidden shell launches and executor cancellation separately. H2b must verify their combination through the actual production executor.
>
> For both Git Bash and PowerShell 7, verify:
>
> - Normal execution and nonzero exit status.
> - Output capture and EOF.
> - Timeout with cleanup Complete.
> - Explicit cancellation after confirmed command startup, with cleanup Complete.
> - Existing Job Object containment and settlement.
> - Hidden console behavior through the actual executor.
>
> Run affected rrg and interactive extension compatibility tests.
>
> Run the existing affected Windows executor regression suite, launcher tests, launch-site detector and compilation checks.
>
> Use bounded fixtures. No machine-wide stress.
>
> ## Boundaries
>
> - No new console policy abstraction.
> - No executor supervision or custody redesign.
> - No daemon/editor migration.
> - No Unix changes.
> - No H3 or H4 implementation.
> - No new dependencies.
> - No full CI.
> - No merge into shell-execution.
>
> ## Workflow
>
> Initial active-run budget: 8–13 minutes, excluding compilation and native verification.
>
> If the hidden flag changes shell behavior, output completeness, cancellation or cleanup, stop and report rather than introducing workarounds.
>
> Archive the task record, commit and push the checkpoint.
>
> Report exact revisions, production changes, native test results, recorded manual evidence, remaining verification limitations and elapsed time.
>
> Stop awaiting review. Do not begin H3.

## Requirements checklist

- [x] Read required context (MAP, plan, H2a archive, fixtures, executor code)
- [x] Append owner desktop evidence to H2a archive; record residual limitations for H-E1
- [ ] Add CREATE_NO_WINDOW to Windows shell executor creation flags — attempted; reverted because existing cleanup regression tests fail deterministically
- [ ] Change Windows rrg outline launch Console::Parent -> Console::Hidden — attempted; reverted with stopped H2b checkpoint
- [x] Keep interactive extension dispatch on Console::Parent (verified unchanged)
- [x] Leave daemon startup unchanged (verified unchanged)
- [ ] Preserve handle list, suspended creation, Job Object, handle closure, resume, cancellation, ownership, cleanup — stop condition triggered: hidden flag changes normal-exit cleanup/termination behavior in existing tests
- [x] Preserve rrg separate stdout/stderr capture and concurrent draining (no code retained)
- [x] Native regression verification through production executor attempted: combined Git Bash + PowerShell 7 test passed under candidate flag, but existing full Windows executor suite failed
- [x] Affected rrg and interactive extension compatibility tests run
- [x] Windows executor suite, launcher tests, launch-site detector and compilation checks run (2 pre-existing-suite regressions under candidate flag)
- [x] Archived task record; commit and push checkpoint (evidence + stopped record only; no production changes)
- [x] Reported outcome, revisions, changes, tests, manual evidence, limitations, elapsed time
