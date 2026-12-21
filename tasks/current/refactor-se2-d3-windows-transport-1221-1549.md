# SE2-D3 — Windows Transport Decomposition

- Agent: Pi
- Started: 2026-12-21T15:49:27+08:00
- Completed: PENDING

## Report

- Outcome: in progress; D3.1 extraction implemented, boundary verification pending.
- What changed: split `windows/transport.rs` into `transport/{resolution,encoding,executor}.rs` with `transport.rs` as module root/re-export surface; added `tasks/archive/verify-se2-d3-equivalence.py`.
- How: mechanical per-item extraction; only module wiring, root re-exports/imports, 19 `pub(super)` visibility tokens within the transport module, whitespace separators and one root `#[allow(unused_imports)]` added.
- Verification: targeted native Windows transport tests passed (11 passed); equivalence script PASS (54 baseline items, 19 `pub(super)` tokens; public/crate surface and `transport/tests.rs` unchanged); `git diff --check` pending re-run.
- Left over: D3 boundary verification pending.

## Original prompt

```text
# SE2-D3 — Windows Transport Decomposition

Use a fresh session.

## Baseline

Repository: `C:\Users\ncode\scripts\gev`

- Accepted SE2 production/test content: `2d9e360`
- Consolidated decomposition baseline: `d41ea63`
- D1 archive: `9589cac566ebee38e1ee0e318d34b7520a285535`
- D2 implementation: `02f04e35d5caed1efadf87ded6e4eba517f44753`
- D2 review: ACCEPT

Fetch and resolve `origin/refactor/se2-d2-windows-native`.

Verify that its tip contains the D2 implementation and that subsequent changes are documentation-only archive changes.

Record the exact branch-point SHA. Require a clean working tree and normal Git write access.

Create `refactor/se2-d3-windows-transport` from the verified D2 archive tip.

Do not merge D1 or D2 into shell-execution.

## Required context

Read:

- Current repository workflow instructions.
- MAP.md.
- The cross-cutting rules and D3 section of `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`.
- D2 task archive and `tasks/archive/verify-se2-d2-equivalence.py`.

## Scope

Implement D3.1 only.

Split `ai/src/exec/windows/transport.rs` into:

- `transport/resolution.rs`: shell selection, executable discovery, Git Bash and PowerShell verification.
- `transport/encoding.rs`: prepared environment, command-line encoding, environment-block construction, transport validation and specification preparation.
- `transport/executor.rs`: concrete WindowsShellExecutor, progress mailbox, execution dispatch and associated guards.

Keep transport.rs as the module root and preserve the existing transport/tests.rs.

Keep mailbox ownership, Drop guard, lock scope and progress publication together.

Do not force a proposed boundary if doing so requires unnecessary ownership exposure.

## Hard constraints

Mechanical extraction only.

Preserve:

- Every existing public and crate-visible path.
- `exec::windows_shell` and `exec::WindowsShellExecutor`.
- ResourceState and ResourceStatus re-exports.
- Existing shell selection and fallback policy.
- Native Git Bash launcher verification.
- Private command environment handling and credential filtering.
- PowerShell 7 verification and UTF-16LE encoding.
- Exact command-line and environment-block limits.
- Freshness checks and refusal semantics.
- Progress thresholds of 100 ms and 4096 bytes.
- Single-slot mailbox replacement, terminal delivery and unwind cleanup.
- All test names, fixtures, cfg gates and assertions.

No new dependencies, bindings, abstractions, public APIs or behavior changes.

Do not modify D1/D2 production or test files except unavoidable and explicitly accounted module wiring.

Do not implement deferred decomposition or host integration.

## Mechanical equivalence

Reuse the D2 reproducible comparison approach.

Provide a separate D3 verification script or extend the existing procedure without losing the ability to verify D2 independently.

Compare every moved item, preserving literals, attributes, constants, safety comments, synchronization and Drop boundaries.

Account for every non-move change and every visibility adjustment.

Verify that effective visibility and public re-export paths remain unchanged.

## Verification

Run targeted native Windows transport tests during extraction.

At the D3 boundary:

- Native Windows AI all-target compilation.
- Broad affected Windows execution tests, excluding warmed_mixed_resource_stability locally.
- Shared custody tests.
- SE1 and SE2b.3 integration targets.
- Native ext4 WSL all-target compilation.
- Affected shared-code tests.
- Test inventory and name parity against D2.
- Mechanical-equivalence verification.
- git diff --check.

Avoid redundant test filters and repeated historical resource-stability campaigns.

Do not disturb unrelated WSL worktree changes.

## Deliverable

Archive the task with exact revisions, module boundaries, before/after source sizes, reproducible equivalence evidence, complete non-move accounting, visibility adjustments and verification results.

Commit and push the D3 feature branch unmerged.

Do not dispatch remote CI, release packaging, poll workflows or merge branches.

Do not update MAP.md prematurely.

Stop for combined D1–D3 independent evaluation.
```
