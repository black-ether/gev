# feat: SE2-H1a restricted Windows launcher interface and encoding

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21 20:17:16 +0800
- Completed: TBD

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
- [ ] Commit and push checkpoint branch (no merge, no full CI).

## Plan

1. Read MAP, accepted SE2-H plan, Windows transport encoding, extension dispatch and rrg outline launch paths.
2. Verify baseline/clean worktree and executable-resolution findings.
3. Add restricted launcher interface + Windows argument/environment encoding with unit/differential tests.
4. Run targeted tests/builds, record evidence, commit and push, write H1b handoff.
