# feat: SE2-H1a restricted Windows launcher interface and encoding

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21 20:17:16 +0800
- Completed: 2026-12-21 20:26:30 +0800

## Report

- Outcome: done for SE2-H1a only; checkpoint branch `feat/se2-host-safety` from baseline `34186ca0efd418a741d500e591f444c0dbe334a8`, implementation commit `23a864b244736588d4860af777aa33ce534eb6d8`, pushed unmerged awaiting review. H1b has not begun.
- What changed:
  - Added `ai/src/launch/mod.rs`: the minimal restricted launcher interface (`LaunchSpec`, `Environment::{Inherit, Replace}`, `Stdio::{Inherit, Null, Pipe}`, `Console::{Parent, Hidden}`) with no raw Win32 flags, and re-exports `launch`, `Child`, `ChildStdout`, `ChildStderr`.
  - Added `ai/src/launch/windows.rs`: launcher-owned UTF-16 command-line quoting and environment-block encoding, interface-boundary stubs for native `launch`/`Child`, and pure/differential tests. Encoding rejects relative/empty/NUL programs, NUL arguments and invalid environment entries content-free, enforces the 32,767 UTF-16 limits including terminators, preserves native `OsString` UTF-16 units, sorts replacement environments case-insensitively, encodes the cleared environment as `[0, 0]`, and represents inherited environment as `None`.
  - Modified `ai/src/lib.rs` to export `launch` on Windows and added one differential test to `ai/src/exec/windows/transport/tests.rs`. Existing executor transport encoding (`ai/src/exec/windows/transport/encoding.rs`) is unchanged.
- How: verified baseline and resolution facts from `launch_check`, `locate_rrg_from`, `run_rrg_outline` and their tests; implemented an independent launcher encoder matching accepted transport expectations without extracting/refactoring transport code; compared outputs against the existing transport encoder and against test-only standard-library launches (`std::process::Command`) parsed with native `CommandLineToArgvW` for command lines and observed with a test-only helper for cleared/replacement environments.
- Verification:
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1`: 9 passed, 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests -- --test-threads=1`: 12 passed, 0 failed (11 existing + new transport/launcher differential).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::transport:: -- --test-threads=1`: 16 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: 6 passed, 0 failed (rrg discovery/resolution baseline).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate extension_preserves_arguments_stdio_cwd_data_and_status -- --test-threads=1`: 1 passed, 0 failed.
  - `cargo check --manifest-path ai/Cargo.toml`: passed; `cargo check --manifest-path cli/Cargo.toml`: passed; `rustfmt --edition 2021 --check --config skip_children=true ai/src/launch/mod.rs ai/src/launch/windows.rs`: clean; `git diff --check`: clean.
  - Baseline resolution verified at `34186ca`: extension `launch_check` canonicalizes the checked package path and validates a native executable before spawn; `locate_rrg_from` picks beside-exe then first PATH file; `run_rrg_outline` uses lexical `std::path::absolute` without canonicalization and passes the selected path as program.
  - Pure encoding evidence only for the new launcher; differential tests use test-only `std::process::Command`/helper launches as references, not the new launcher. No native `CreateProcessW`, handle, stdio, cwd or console execution behavior was exercised.
- Left over / H1b handoff:
  - Replace the deliberate H1a `launch`/`Child` stubs with native `CreateProcessW` creation and cleanup, preserving `LaunchSpec` and `Child` interface obligations: selected absolute application identity (no PATH/PATHEXT search or recanonicalization), mutable UTF-16 command line and explicit environment pointer/block, cwd, inherited/null/pipe stdio with exactly child duplicates in a `STARTUPINFOEX` handle list, `Parent`/`Hidden` console policies, direct-child `id`/`wait`/`try_wait`/`kill`/`wait_with_output`, concurrent pipe draining, and closing all parent/partial handles on success and failure. No production console flag changes yet.
  - Native H1b tests must cover actual executable identity with same-named PATH/PATHEXT decoys, native argv/env fidelity including large valid command lines, inherited/null/pipe stdio, concurrent stdout/stderr draining, nonzero exit, direct kill, cwd, failure mapping, handle-count return on success/injected failure, and the four reverse-inheritance fixture groups from the accepted plan. Native launch behavior remains unverified in H1a.
  - No production CLI caller migration (H1c), executor acquisition/supervision/custody changes, new dependencies, file redirection, detached launching, production console flags, full CI dispatch or merge into `shell-execution`.
- Decisions differing from accepted plan: none substantive. `launch` and `Child` exist as the frozen H1a interface boundary with H1b-only stubs; encoding is independently implemented rather than extracted from transport per the plan.
- Elapsed implementation and verification time: started 2026-12-21 20:17:16 +0800; implementation commit at 20:25:55 +0800 (8m39s wall including compilation/test execution); closeout at 20:26:30 +0800. Active implementation excluding build/test execution was about 6–7 minutes.

## Original prompt

> before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else
>
> # SE2-H1a — Restricted Windows Launcher Interface and Encoding
>
> Repository: `C:\Users\ncode\scripts\gev`
>
> Baseline: `34186ca0efd418a741d500e591f444c0dbe334a8`
>
> Create branch: `feat/se2-host-safety`
>
> ## Required context
>
> Read:
>
> - `MAP.md`.
> - Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md` (SE2-H-P1-C1).
> "C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
> - Relevant Windows transport encoding code.
> - Existing extension dispatch and rrg outline launch paths.
>
> The revised implementation plan is accepted. This assignment authorizes H1a only.
>
> ## Implementation
>
> 1. Verify the baseline revision, clean worktree and executable-resolution findings in the accepted plan.
> 2. Establish the minimal restricted launcher interface required by the two immediate CLI consumers.
> 3. Implement launcher-owned Windows argument quoting and environment-block encoding.
> 4. Preserve existing executable selection, argv, environment, cwd and stdio semantics.
> 5. Add pure and differential compatibility tests.
>
> Keep the existing executor transport encoding unchanged unless an identical primitive can be shared without semantic changes or unnecessary restructuring.
>
> ## Verification
>
> Cover:
>
> - Empty arguments.
> - Spaces and embedded quotes.
> - Trailing backslashes.
> - Unicode and Windows-native string representation.
> - Cleared and replacement environments.
> - Environment ordering and invalid-input behavior.
> - Large but valid command lines.
> - Already-selected executable identity.
> - Existing transport encoding regression tests.
>
> Distinguish pure encoding evidence from native launch behavior that remains to be verified in H1b.
>
> ## Boundaries
>
> Do not:
>
> - Implement native CreateProcessW acquisition or handle management.
> - Migrate production CLI callers.
> - Change executor acquisition, supervision or custody.
> - Change production console flags.
> - Add file redirection, detached launching or speculative interfaces.
> - Introduce new dependencies.
> - Begin H1b.
> - Dispatch full CI.
>
> ## Workflow
>
> Initial active implementation budget: 15–20 minutes, excluding compilation and test execution.
>
> If an unresolved compatibility or architectural issue appears, stop and report it rather than expanding the scope.
>
> Run targeted tests and affected compilation checks. Commit and push the checkpoint branch without merging into `shell-execution`.
>
> ## Closeout
>
> Report:
>
> - Baseline and resulting commit SHA.
> - Files changed.
> - Final interface and encoding contract.
> - Compatibility evidence and exact test results.
> - Any unresolved behavior requiring native verification.
> - Implementation decisions that differ from the accepted plan.
> - Elapsed implementation and verification time.
>
> Prepare a concise H1b handoff identifying the interfaces, ownership obligations and native tests that the next implementation agent must complete.
>
> Stop at H1a awaiting review.

## Requirements checklist

- [x] Verify baseline revision, clean worktree and executable-resolution findings.
- [x] Create branch `feat/se2-host-safety`.
- [x] Establish minimal restricted launcher interface for the two immediate CLI consumers.
- [x] Implement launcher-owned Windows argument quoting.
- [x] Implement launcher-owned Windows environment-block encoding.
- [x] Preserve executable selection, argv, environment, cwd and stdio semantics.
- [x] Add pure and differential compatibility tests covering required cases.
- [x] Keep executor transport encoding unchanged.
- [x] Run targeted tests and affected compilation checks.
- [x] Commit and push checkpoint branch (no merge, no full CI).

## Plan

1. Read MAP, accepted SE2-H plan, Windows transport encoding, extension dispatch and rrg outline launch paths.
2. Verify baseline/clean worktree and executable-resolution findings.
3. Add restricted launcher interface + Windows argument/environment encoding with unit/differential tests.
4. Run targeted tests/builds, record evidence, commit and push, write H1b handoff.
