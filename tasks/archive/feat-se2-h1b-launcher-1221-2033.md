# SE2-H1b native restricted Windows launcher

- Agent: Codex
- Started: 2026-12-21 20:33:26 +0800
- Completed: 2026-12-21 20:49:09 +08:00

## Report

**Done for H1b.** Branch `feat/se2-host-safety` started clean at `c97254af0ef77bfbe3096366bbeec2c9188d6d92`. The verified implementation is `385a1e09f2a4dbce8e0d80c3c01024e3fe3b8393`. The closing commit archives this record only. No merge or full CI.

**Changes.** Updated `ai/Cargo.toml`, `ai/src/launch/{mod.rs,windows.rs,windows/native.rs,windows/native_tests.rs}`, and test-only `ai/src/exec/windows/{test_seams.rs,tests/mod.rs,tests/launcher.rs}`. Enabled ordinal comparison and test-only console bindings in the pinned windows-sys crate. No new dependencies, caller migrations, production flag changes or executor behavior changes.

**Ownership and lifecycle.** `CreateProcessW` receives the selected absolute application, mutable command line, cwd and inherited or replacement Unicode environment. Non-inheritable endpoints supply temporary inheritable duplicates. Only those duplicates enter the aligned, heap-backed `STARTUPINFOEXW` list. An empty list disables inheritance. RAII releases partial acquisitions, deletes only initialized lists and closes every temporary parent copy on success and error. Native failures preserve the OS code. Success closes the primary thread handle and transfers the process and readers to Child. Waiting checks the signal before reading all 32 exit bits. Kill targets the direct handle, drop leaves the child running, and two captured streams drain concurrently. With no stdin writer in H1a, piped input supplies EOF.

**Native compatibility.** Four initially failing differentials now match Command. Unpaired environment names and values survive, as does a 40,007-unit Unicode block. The 32,767-unit command-line bound remains separate, consistent with [CreateProcessW](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw). Fixed escaping before embedded quotes and removed the verbatim cwd prefix only for unchanged Windows resolution. Tests also covered PATH/PATHEXT decoys, lexical argv[0], empty and native arguments, a 32,000-character argument, relative cwd, all stream modes, 256 KiB per output stream, exit 259 and high bits, direct kill with a surviving descendant and live-child drop.

**Verification on native Windows** yielded 179 distinct passing tests with no failures or ignores.

- `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1` passed 22.
- `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::launcher:: -- --test-threads=1` passed 6, included in the next command.
- `cargo test --manifest-path ai/Cargo.toml --lib exec::windows:: -- --test-threads=1` passed 157.
- `cargo check --manifest-path ai/Cargo.toml` and `cargo check --manifest-path cli/Cargo.toml` passed. Launcher and new fixture rustfmt checks and `git diff --check` passed.

**Inheritance evidence**

1. Paused real acquisition after ownership publication to the lease. Kernel object comparisons found the executor's intended stdin and writer in its child, none of the launcher's three exposed duplicates, and neither executor handle in the concurrent restricted child. Merged output reached EOF while the unrelated child lived.
2. Forced assignment failure and protected both handles against close. The expected caught terminal disposal panic left a charged retained lease. The restricted child received neither handle. EOF followed fixture release of the lease's writer while the child remained alive.
3. The deliberate unrestricted Command control inherited both objects and held the actual executor reader pending after executor exit. Ending only the control released EOF with the restricted child still alive.
4. Partial duplication, injected pre-create failure and missing-image creation preserved errors 6, 5 and 2. No child marker, surviving duplicate or connected writer remained. The initial cold count check failed. A separate Command missing-image lookup reproduced the one-time 138 to 145 increase. Success and repeated failures returned exactly to the independently warmed baseline. With all parent streams absent, an inheritable pipe was excluded.

**Left over and H1c handoff.** No substantive plan deviation or missing H1b verification. Existing test-build unused-import warnings remain in `ai/src/exec/windows.rs`. The executor encoder has the same backslash-before-quote pattern and was left untouched for separate review. After acceptance, H1c can migrate extension dispatch and rrg with their selected paths, final environments and stream policies, audit reachable launches and freeze the detector allowlist. Keep Parent until H2 evaluates Hidden and interactive desktop behavior. No host attachment. Awaiting review.

**Time.** 15m 43s elapsed to closeout. About 12 minutes of active implementation, investigation and review, with about 5 minutes of build and verification runs, partly overlapping.

## R1 archive verification (2026-12-21)

- Archive located at `tasks/archive/feat-se2-h1b-launcher-1221-2033.md`, added by final checkpoint `082ef686d6c62b98a46fadb65baec8a5e49ee5c6`; that commit changes only this record. R1 independently checked commit ancestry (`c97254af0ef77bfbe3096366bbeec2c9188d6d92` -> `385a1e09f2a4dbce8e0d80c3c01024e3fe3b8393` -> `082ef686d6c62b98a46fadb65baec8a5e49ee5c6`), the implementation commits (`8c33df7`, `1c0ac51`, `385a1e0`) and the changed-file list. No original prompt text was altered or invented.
- Implementation-reported evidence (not re-executed in R1): the 22 launch, 6 launcher-fixture and 157 `exec::windows` test results (179 distinct passing, no failures or ignores), compilation/rustfmt/diff checks, compatibility differentials and four inheritance fixture-group results in the report above. R1 did not repeat H1b's complete native suite.
- Independently verified by R1 source inspection: the launcher's embedded-quote escape doubles all preceding backslashes plus one before the quote (`ai/src/launch/windows.rs:171-177`); the H1b changes are confined to the launcher and test seams listed above and leave executor encoding unchanged.
- Piped-stdin immediate-EOF limitation: `LaunchSpec` exposes no stdin writer. `Stdio::Pipe` on stdin creates a pipe and drops its writer immediately (`ai/src/launch/windows/native.rs:89-97`), so the child sees immediate EOF rather than a held-open or writable stdin stream. Inherited stdin (`Stdio::Inherit`) is a separate mode.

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
