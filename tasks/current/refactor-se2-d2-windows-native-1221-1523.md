# SE2-D2 — Windows Native Production Decomposition

- Agent: Pi
- Started: 2026-12-21T15:22:59+08:00
- Completed: pending

## Original prompt

```text
# SE2-D2 — Windows Native Production Decomposition

Use a fresh session.

## Baseline

Repository: `C:\Users\ncode\scripts\gev`

- Accepted SE2 production/test content: `2d9e360`
- Consolidated decomposition baseline: `d41ea63`
- D1 implementation: `a1fcdd46a8592c9b8f60136d3895773262c382b3`
- D1 archive and branch tip: `9589cac`
- D1 review: ACCEPT

Fetch and verify that `origin/refactor/se2-d1-test-separation` resolves to `9589cac`, with the expected ancestry and documentation-only archive tail.

Require a clean working tree and normal Git write access. Stop if these conditions fail.

Create branch `refactor/se2-d2-windows-native` from `9589cac`.

Do not merge D1 into shell-execution.

## Required context

Read:

- Current repository workflow instructions.
- `MAP.md`.
- `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`: current source facts, cross-cutting rules and D2 checkpoints.
- `tasks/archive/refactor-se2-d1-test-separation-1221-1458.md`: equivalence method, non-move accounting and relevant verification evidence.

Do not load the deferred decomposition sections unless required to resolve an explicit boundary question.

## Scope

Implement D2.1 and D2.2 only.

### D2.1 — Ownership, acquisition and lease

Extract the proposed responsibilities into:

- `windows/handle.rs`
- `windows/lease.rs`
- `windows/registry.rs`
- `windows/acquisition.rs`

Keep ownership-sensitive types, their Drop implementations and associated cleanup transitions together.

Preserve the process-lifetime registry anchor.

Keep PublishedProcess and all its implementations, including emergency cleanup, together.

### D2.2 — Native wrappers, specification and supervision

Extract the proposed responsibilities into:

- `windows/native.rs`
- `windows/spec.rs`
- `windows/supervision.rs`

Move existing Win32 wrappers without changing their implementation or introducing new bindings.

Preserve supervision ordering, terminal precedence, panic boundaries and cleanup proofs.

Reduce windows.rs to appropriate module wiring and genuinely shared items.

## Hard constraints

- Mechanical extraction only.
- No production behavior changes.
- No new abstraction, accessor layer, locking helper or dependency.
- No public API changes.
- Preserve all existing cfg gates and test hooks.
- Preserve field declaration order, initialization order, Drop behavior, lock scopes and catch_unwind boundaries.
- Preserve all native call arguments, safety comments, constants, error strings and synchronization operations.
- Preserve D1 test names, fixtures and self-spawn paths.
- Do not change transport.rs, reader.rs or combined.rs logic.
- Do not implement D3 or deferred production decomposition.

Use the minimum internal visibility required for module wiring.

If a proposed split requires broad exposure of mutable ownership fields or visibility beyond the owning Windows module, stop at that boundary and report. Do not force the planned file tree at the expense of encapsulation.

## Mechanical equivalence

Reuse D1's literal-preserving per-item comparison method.

Compare every moved function, type, impl, attribute, constant, static, safety comment and synchronization operation against the D1 baseline.

Normalize only explicitly approved module wiring, qualified-path adjustments, visibility and whitespace outside literals.

Account for every non-move change.

Preserve the comparison procedure or script in a reproducible form for Hana's final independent evaluation.

## Verification

Use targeted native Windows tests after D2.1 and D2.2.

At the D2 boundary:

- Native Windows AI all-target compilation.
- Broad affected Windows library tests, excluding warmed_mixed_resource_stability locally.
- Shared custody tests.
- SE1 and SE2b.3 integration targets.
- Native ext4 WSL all-target compilation and affected shared-code tests.
- Test inventory and name parity against D1.
- Mechanical-equivalence and non-move evidence.
- git diff --check.

Do not repeat narrower filters after successful broader verification unless investigating a failure.

Do not repeat historical resource-stability campaigns.

Do not disturb unrelated changes in existing WSL checkouts.

## Deliverable

Archive the task with exact revisions, module ownership boundaries, before/after source sizes, reproducible equivalence evidence, all non-move changes, visibility adjustments, verification results and remaining limitations.

Commit and push the D2 feature branch unmerged.

Do not dispatch remote CI, poll workflows, merge branches or begin D3.

Stop for review.
```

## Checkpoints

### D2.1 — Ownership, acquisition and lease

- Extracted `handle.rs` (handle types, ownership/close helpers and residual message), `lease.rs` (assignment/resume classification, child stdio, prelaunch setup, lease/backend and unified cleanup), `registry.rs` (process-lifetime anchored registry plus fixture/capacity constructors and Drop anchor), and `acquisition.rs` (pre-creation ownership, acquisition guard/slot, published process and emergency cleanup impl).
- `windows.rs` retains module wiring/re-exports and the remaining spec/native/supervision/shared items for D2.2.
- Mechanical equivalence at this checkpoint: `tasks/archive/verify-se2-d2-equivalence.py` matched all 93 baseline non-import production items after approved normalization (88 added `pub(super)` tokens within the Windows module; 2 qualified-path adjustments `super::custody` -> `crate::exec::custody` -> normalized back to `super::custody`); header exact; all baseline import/module declarations accounted.
- Targeted verification: `cargo check --manifest-path ai/Cargo.toml --all-targets` passed (Windows native, zero warnings from gev-ai); `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests:: -- --skip warmed_mixed_resource_stability` passed (1 helper + 1 helper + 109 tests, 460 filtered matching D1 569 inventory); `git diff --check` passed.

### D2.2 — Native wrappers, specification and supervision

- Extracted `native.rs` (direct Win32 wrappers plus `ProcThreadAttributeList`/attribute helpers and `CLEANUP_EXIT_CODE`), `spec.rs` (`WindowsProcessSpec`, `WindowsProcessRun`, validations, `pre_spawn_run`) and `supervision.rs` (`TerminalCause`, `SupervisionOutcome`, supervision, `execute_process`, `execute_with_output`).
- Moved `install_private_job`/`configure_private_job`/`create_private_job` with their setup owner (`PrelaunchSetup`) in `lease.rs`; normalized top-level blank-line separators in moved files.
- Reduced `windows.rs` to the module header, module declarations (`combined`, `reader`, `pub mod transport`, D2 modules, test seam/test/tests declarations), re-export imports and the two shared constants (`SUPERVISOR_POLL_SLICE`, `TERMINATION_SETTLEMENT_BOUND`).
- Equivalence at D2: same script passes all 93 baseline non-import items (108 added `pub(super)` tokens; 2 qualified-path adjustments; per-module digests recorded in final report/archive).
- Targeted verification: `cargo check --manifest-path ai/Cargo.toml --all-targets` passed with zero `gev-ai` warnings; `exec::windows::tests::supervision::` 22 passed; `exec::windows::tests::prelaunch::` 1 helper + 9 passed; `git diff --check` passed.
