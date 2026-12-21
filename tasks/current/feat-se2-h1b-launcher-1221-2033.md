# SE2-H1b native restricted Windows launcher

- Agent: Codex
- Started: 2026-12-21 20:33:26 +0800
- Completed: pending

## Requirements

- [x] Verify branch, revision, H1a ancestry, clean status and Git writes.
- [x] Implement restricted Windows acquisition and child lifecycle.
- [x] Preserve native Windows argv, environment and working directory semantics.
- [x] Verify failure cleanup and bidirectional inheritance.
- [x] Run affected regression tests and compilation checks.

## Closeout

- Archive H1b verification and H1c handoff.

## Original prompt

> # SE2-H1b — Native Restricted Windows Launcher
>
> Branch: `feat/se2-host-safety`
>
> Required starting revision:
> `c97254af0ef77bfbe3096366bbeec2c9188d6d92`
>
> Accepted H1a implementation:
> `23a864b244736588d4860af777aa33ce534eb6d8`
>
> H1a is accepted. This assignment authorizes H1b only.
>
> ## Required context
>
> Read:
>
> - `MAP.md`.
> - Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md` (SE2-H-P1-C1).
> "C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
> - `tasks/archive/feat-se2-h1a-launcher-1221-2017.md`.
> - `ai/src/launch/mod.rs`.
> - `ai/src/launch/windows.rs`.
> - Relevant accepted Windows executor native acquisition, handle ownership and test fixture code.
>
> Verify the branch, exact starting revision, clean worktree and Git write access before implementation.
>
> ## H1b.1 — Native acquisition and ownership
>
> Replace the H1a unsupported boundary stubs with native Windows implementation.
>
> Implement:
>
> - CreateProcessW using the already-selected absolute application path.
> - STARTUPINFOEXW and correctly allocated, aligned and lifetime-safe attribute storage.
> - PROC_THREAD_ATTRIBUTE_HANDLE_LIST containing exactly the intended inheritable child handles.
> - Non-inheritable ordinary handles and narrowly scoped inheritable child-side duplicates.
> - Explicit inherited, null and piped stdio.
> - Correct environment-block and cwd handling.
> - Native error-code preservation.
> - Deterministic cleanup of all partially acquired resources.
>
> Close temporary inheritable parent copies on every success and failure path.
>
> When no inherited handles are required, disable inheritance.
>
> Preserve the H1a interface unless a demonstrated native incompatibility requires review.
>
> Do not introduce job containment, suspended creation, executor custody, process-tree termination or a generic supervision framework.
>
> ## H1b.2 — Child lifecycle and output
>
> Implement the existing Child boundary:
>
> - wait and try_wait.
> - Direct-child kill.
> - Raw Windows exit-code preservation.
> - Owned stdout/stderr readers.
> - Concurrent stdout/stderr draining.
> - Handle disposal on Drop without implicit process termination.
>
> Preserve ordinary std::process::Command caller semantics. Do not import executor-specific cleanup policy into ordinary host launches.
>
> Verify concurrent draining using a bounded fixture that writes enough data to both streams to expose sequential-drain deadlock.
>
> ## H1b.3 — Native compatibility and inheritance verification
>
> Verify actual native behavior, not merely encoded representations.
>
> Cover:
>
> - Selected executable identity without additional PATH/PATHEXT search or canonicalization.
> - Empty arguments, Unicode, quotes, spaces and trailing backslashes.
> - Large valid command lines.
> - Inherited, cleared and replacement environments.
> - Working directory.
> - Inherited/null/piped stdio.
> - Concurrent stdout/stderr capture.
> - Wait, try_wait, kill and exit-code fidelity.
> - Preparation and creation failures.
> - Handle-count return to baseline.
>
> Resolve two H1a compatibility questions:
>
> 1. Whether rejecting unpaired UTF-16 environment code units preserves existing caller behavior.
> 2. Whether the environment-block size restriction is justified independently of the Windows command-line limit.
>
> Do not silently impose executor transport restrictions on ordinary launcher callers. Report any necessary compatibility decision.
>
> ## Native inheritance safety
>
> Implement the accepted plan's four reverse-inheritance fixture groups:
>
> 1. Restricted launches concurrent with actual executor-owned inheritable pipe handles.
> 2. Restricted launches while an exceptional retained executor lease owns inheritable child-stdio handles.
> 3. Unrelated child lifetime versus executor EOF, with a deliberate unrestricted positive control.
> 4. Launcher preparation/creation failure leaving no inheritable duplicate or leaked resource.
>
> Also verify the opposite direction: executor children must not inherit the restricted launcher's temporary inheritable handles.
>
> Use deterministic test synchronization around actual inheritance exposure windows. A probabilistic concurrent stress loop alone is insufficient.
>
> Reuse existing native fixtures and test seams where appropriate. Any additional executor access must remain test-only and must not alter production ownership or supervision.
>
> ## Console boundary
>
> Implement the native mechanism required by Parent and candidate Hidden policies.
>
> Do not change existing production creation flags.
>
> H2 owns the console policy decision and interactive desktop verification.
>
> ## Non-goals
>
> - No production CLI caller migration.
> - No editor or daemon migration.
> - No changes to accepted executor acquisition, supervision or custody semantics.
> - No shared transport encoding refactor.
> - No file redirection or detached production launching.
> - No new third-party dependencies.
> - No host attachment.
> - No H1c or H2 implementation.
> - No full CI.
>
> ## Workflow
>
> H1b.1, H1b.2 and H1b.3 are internal checkpoints. If the work exceeds the initial budget, stop at a coherent checkpoint and report remaining work. Do not sacrifice native safety verification to meet the budget.
>
> Run targeted native Windows tests, existing affected executor regression tests and compilation checks.
>
> Use small bounded fixtures. Do not perform machine-wide resource stress.
>
> If a native compatibility issue or ownership ambiguity cannot be resolved without changing accepted behavior, stop and report the evidence.
>
> Commit and push the checkpoint branch. Do not merge into shell-execution.
>
> ## Closeout
>
> Report:
>
> - Starting revision and resulting commit SHA.
> - Files changed.
> - Native acquisition and ownership design.
> - Partial-failure cleanup paths.
> - Child lifecycle and concurrent draining behavior.
> - Compatibility findings.
> - Exact native test commands and results.
> - Evidence for each inheritance fixture group, including positive controls.
> - Any unavailable or incomplete verification.
> - Deviations from the accepted plan.
> - Active implementation and verification time.
>
> Prepare the H1c handoff only after H1b's native verification is complete.
>
> Stop awaiting review.
