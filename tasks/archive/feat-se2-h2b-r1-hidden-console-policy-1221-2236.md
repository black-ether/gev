# feat — SE2-H2b-R1 hidden console policy completion

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21T22:36:11+08:00 (2026-12-21T14:36:11Z)
- Completed: 2026-12-21T22:45:29+08:00 (2026-12-21T14:45:29Z)
- Starting baseline: `9da5c5e813e5219b0db90287efa4d65b200c9c82` on `feat/se2-host-safety`
- Resulting revision: this closing commit on `feat/se2-host-safety` (parent `9da5c5e813e5219b0db90287efa4d65b200c9c82`); exact hash reported in the final reply. This commit also tracks the prior investigation record `tasks/archive/debug-se2-h2-r1-hidden-console-cleanup-1221-2231.md`.

## Report

- **Outcome:** Done. Restored the H2b hidden-console production policy, corrected the two affected normal-exit cleanup test contracts using observed job state, restored combined production-executor coverage for Git Bash and PowerShell 7, verified all assigned suites/checks, archived and pushed. No cleanup algorithm change, assertion weakening, H3, H4 implementation, Unix change, full CI or merge.
- **What changed:**
  - `ai/src/exec/windows/supervision.rs`: added `CREATE_NO_WINDOW` to the existing Windows executor creation flags (`CREATE_NO_WINDOW | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`). Handle list, suspended creation, Job Object assignment, handle closure, resume ordering and cleanup algorithm are unchanged.
  - `cli/src/document.rs`: Windows rrg outline launch changed from `Console::Parent` to `Console::Hidden`; null stdin, separate stdout/stderr pipes and `wait_with_output` concurrent draining preserved.
  - `cli/src/extensions.rs`: interactive extension dispatch remains `Console::Parent` (unchanged).
  - `cli/src/daemon.rs`: daemon startup unchanged.
  - `ai/src/exec/windows/tests/support.rs`: added a test-only `console_probe` mode to the existing native helper (GetConsoleWindow, code pages, CONIN$/CONOUT$, console process count, stdio types, stdin EOF) and the shared test-only contract helper `assert_normal_exit_job_termination_contract`.
  - `ai/src/exec/windows/tests/supervision.rs` and `ai/src/exec/windows/tests/joint.rs`: replaced the zero-job-termination assertions in the two affected normal-exit cases with the observed-state contract, preserving all existing outcome, cleanup, `live_members`, custody, panic and ownership assertions.
  - `ai/src/exec/windows/tests/console.rs`: added `production_executor_h2b_git_bash_and_powershell7_regression` through the production executor (`execute_prepared`) for both Git Bash and PowerShell 7.
  - `tasks/archive/debug-se2-h2-r1-hidden-console-cleanup-1221-2231.md`: tracked the prior H2-R1 investigation record as requested.
- **Corrected test contract:**
  - `assert_normal_exit_job_termination_contract` requires `job_termination_observations().len() == terminate_job_calls()` and `terminate_job_calls() <= 1`.
  - Zero calls are permitted when settlement is already proven without termination.
  - One call is permitted only when the captured pre-call observation has `leader_signaled=true`, a concrete nonempty active count (`active=Some(n)` with `n > 0`), `assignment=Confirmed` and `query_error=None`. Terminations before leader exit, with no concrete live member, after positive proof, with a query error, or more than once are rejected. No image-name or PID special-casing is used.
  - `supervision::normal_process_exit_is_reclaimed_with_complete_cleanup` additionally keeps `CLEANUP_CALLS == 1`, zero `TerminateProcess` calls, `Exited(0)`, `CleanupStatus::Complete`, `live_members == Some(0)`, cleared custody id and confirmed/released state.
  - `joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof` keeps the one-cleanup-call, ownership/attempt, reclaimed-phase and panic-payload assertions; its final-drain panic case now checks the same contract and zero `TerminateProcess` calls.
- **Restored combined production-executor regression coverage:** the new combined test exercises both Git Bash and PowerShell 7 through `execute_prepared`: normal exit and nonzero exit 7 with captured stdout/stderr completeness and stream EOF; hidden console behavior observed by a child of the production shell (`GetConsoleWindow=none`, code pages `65001/65001`, `CONIN$`/`CONOUT$` open, pipe stdio `type=3`, `stdin_bytes=0`, EOF yes, observed console process count 4 Git Bash / 2 PowerShell 7); timeout `CleanupStatus::Complete`; explicit cancellation after marker-confirmed startup with `CleanupStatus::Complete`; descendant containment/settlement after shell leader exit with the contained descendant terminated; and registry settlement (`Reclaimed`, attempt 1, uncharged `Disposed`, no retained custody id) for every run.
- **How:** Kept the production cleanup proof/termination algorithm untouched. Used existing test seam accounting (`terminate_job_calls`, `job_termination_observations`, `CLEANUP_CALLS`) and added only narrow test-only helper/probe support. The new combined coverage drives the real production executor and private Job Object for both supported shells with bounded fixtures and no timeout increases/grace sleeps.
- **H4 handoff:** Hidden-console infrastructure (`conhost.exe`) participates in Job Object active-process accounting and aggregate memory accounting because it is a real job member alongside the shell/host child. Do not introduce resource-limit exemptions for it and do not implement H4 in this task. The measured console-host timing from the H2-R1 investigation (roughly 1.9–2.45 ms after leader exit on the observed build) is observational, not a guaranteed Windows bound. H4 must account for hidden-console infrastructure without exemptions.
- **Verification:**
  - Repeated exact corrected tests 5/5 each passed (`normal_process_exit_is_reclaimed_with_complete_cleanup`, `running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof`), tolerating settlement timing without masking incorrect termination.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows`: 163 passed, 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console::production_executor_h2b_git_bash_and_powershell7_regression -- --exact --nocapture`: 1 passed; observed hidden-console output as noted above.
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1`: 25 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: 6 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: 49 passed, 0 failed (includes CLI rrg outline tests).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: 26 passed, 0 failed (includes extension launch/ownership tests).
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`, `cargo check --manifest-path cli/Cargo.toml --all-targets`, `cargo check --manifest-path tui/Cargo.toml --all-targets`: all passed. Pre-existing warnings only (8 `se1_shell` unused-Result warnings plus the two pre-existing unused imports in `ai/src/exec/windows.rs`); no new warnings from touched code.
  - `python3 scripts/check-windows-launchers.py`: passed, `reviewed=25 findings=48 path-test-only=23` categories `[accepted-native-executor=1, deferred-site=2, production-non-windows=5, restricted-launcher=1, restricted-launcher-caller=2, test-only=37]`.
  - `git diff --check`: clean; no full CI or merge.
- **Left over / limitations:** Hidden-console normal exit can still perform one pre-proof `TerminateJobObject` against the transient console host and incur the existing 10 ms settlement poll slice; this is accepted by the corrected test contract and was not hidden or optimized. The timing measurement is observational on native Windows build `10.0.26300`, not a guaranteed bound. Inherited H-E1 manual limitations remain from H2a: physical interactive Ctrl+Break is unverified (keyboard lacks Break) and separate ordinary conhost vs Windows Terminal manual verification was not evidenced. No resource-limit exemptions or H4 implementation were introduced. No Unix, H3, ownership/custody redesign, cleanup algorithm, grace-sleep, timeout-increase or settlement-proof changes.
- **Elapsed:** Started 2026-12-21T22:36:11+08:00; Completed 2026-12-21T22:45:29+08:00 (~9m18s wall; active implementation excluding compilation/native verification ~4m).

## Original prompt

before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else

SE2-H2b-R1 — Hidden Console Policy CompletionRestore the H2b candidate production changes:

Add CREATE_NO_WINDOW to existing Windows executor creation flags.

Set Windows rrg outline launches to Console::Hidden.

Keep interactive extension launches on Console::Parent.

Leave daemon startup unchanged.

Do not change the executor cleanup algorithm.

Test corrections

Revise the two affected tests:

supervision::normal_process_exit_is_reclaimed_with_complete_cleanup

joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof

The native investigation established that CREATE_NO_WINDOW introduces a real console-host job member that can remain active briefly after leader exit.

Permit zero or one pre-proof TerminateJobObject call according to observed job state.

Do not merely replace the zero-call assertion with an unconditional one-call assertion or an unrestricted upper bound.

Preserve verification of:

No unnecessary termination when settlement is already proven.

No repeated or post-proof termination.

Zero direct TerminateProcess calls in these normal-exit cases.

Original leader exit outcome.

Complete cleanup and zero remaining active job members.

Existing panic and ownership guarantees.

Use existing test instrumentation where possible. Keep any additional instrumentation test-only and narrowly scoped.

Do not special-case conhost.exe by image name or PID.

Regression verification

Restore the combined H2b production-executor regression coverage for Git Bash and PowerShell 7:

Normal and nonzero exit.

Output completeness and EOF.

Timeout.

Explicit cancellation after startup.

Descendant containment and settlement.

Hidden console behavior.

Run the affected Windows executor suite, launcher suite, CLI rrg and extension tests, compilation checks and launch-site detector.

Repeat the two corrected exact tests to check that the assertions tolerate legitimate settlement timing differences without masking incorrect termination.

H4 handoff

Record that hidden-console infrastructure participates in Job Object active-process and aggregate memory accounting.

The measured console-host timing is observational, not a guaranteed Windows bound.

Do not introduce resource-limit exemptions or implement H4.

Boundaries

No production cleanup algorithm changes.

No grace sleeps or timeout increases.

No weakening settlement proof.

No ownership or custody redesign.

No Unix changes.

No H3 or H4 implementation.

No full CI or merge.

Initial active implementation budget: 5–10 minutes, excluding compilation and native verification.

Archive the task, commit and push.

Report exact revisions, corrected test contracts, native results, remaining limitations and elapsed time.

Stop awaiting review.

## Requirements checklist

- [x] Add `CREATE_NO_WINDOW` to existing Windows executor creation flags.
- [x] Set Windows rrg outline launches to `Console::Hidden`.
- [x] Keep interactive extension launches on `Console::Parent`; leave daemon startup unchanged.
- [x] Do not change executor cleanup algorithm.
- [x] Revise the two affected tests to allow zero or one pre-proof `TerminateJobObject` based on observed job state, preserving proof/replay/`TerminateProcess`/outcome/cleanup/panic/ownership guarantees.
- [x] Keep extra instrumentation test-only and narrowly scoped; no `conhost.exe` image/PID special-casing.
- [x] Restore combined H2b production-executor regression coverage for Git Bash and PowerShell 7 (normal/nonzero exit, output completeness/EOF, timeout, explicit cancellation, descendant containment/settlement, hidden console).
- [x] Run affected Windows executor suite, launcher suite, CLI rrg and extension tests, compilation checks, launch-site detector, and repeat corrected exact tests.
- [x] Record H4 handoff re hidden-console infrastructure in Job Object active-process/aggregate memory accounting and observational timing; no exemptions or H4 implementation.
- [x] Respect boundaries (no cleanup changes, grace sleeps, assertion weakening, ownership redesign, Unix/H3/H4 changes, full CI or merge).
- [x] Archive task, commit and push (also commit prior debug investigation record).
- [x] Report exact revisions, corrected test contracts, native results, remaining limitations and elapsed time.
