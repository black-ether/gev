# SE2b.1a — Windows Ownership Foundation

## Report

- Outcome: done (reviewed addendum and native Windows ownership
  foundation implemented, locally verified on native Windows, pushed
  unmerged; no focused Windows CI scope exists, and the full matrix was
  not dispatched because no shared change warrants it).
- Baseline and implementation SHAs:
  - Baseline `shell-execution` HEAD before branch creation:
    `07dfa6cf65b281ef5223e79cd3a82c670ed9f6d5`.
  - Verified ancestors before editing: accepted SE2b.0 implementation
    `aa942bac220763c241094c499c28b3982f082285` and documentation
    closeout `07dfa6c`.
  - **Implementation revision:
    `2a7ae1d05b39e15cee12a0e8f8530f0492c62485`** (`feat: add SE2b.1a
    Windows ownership foundation`). This task-record archive commit is
    documentation-only after the implementation revision.
- Specification addendum location:
  `docs/SE2B1-IMPLEMENTATION-SPEC.md`. It records the reviewed Codex
  amendments covering durable pre-creation ownership, assignment/resume
  separation, cancellation/deadline precedence, owned-job cleanup proof,
  restricted inheritance and reverse-inheritance host gates, named-pipe
  security and endpoint verification, stable overlapped ownership,
  independent process/reader settlement, bounded observation/cleanup/drain
  policies, terminal-retention obligation SE2b-R1, and the five slices
  1a–1e.
- Ownership primitives and guarantees (`ai/src/exec/windows.rs`, new
  private `#[cfg(windows)]` module; `ai/src/exec/mod.rs` declares it):
  - `OwnedHandle` owns exactly one valid closeable native handle, is
    move-only (no `Clone`/`Copy`), rejects the API-specific failure
    sentinel via separate `from_null_on_failure` and
    `from_invalid_value_on_failure` constructors, closes exactly once
    through explicit consumption, and has an inert `Drop` (no hidden
    close; leaks rather than destructively cleans up on unwind).
    `SettlementHandle` is a distinct move-only type for resources needing
    confirmed settlement and exposes no ordinary close; only backend
    terminal paths close it after reclamation, ownership loss or recorded
    abandonment.
  - `WindowsLease` owns the settlement-required process handle and
    disposable thread handle from a simulated successful creation; its
    `Drop` is inert. `WindowsBackend` implements the accepted
    `CustodyBackend`/`Lease` contract. In 1a `attempt` honestly quarantines
    residual ownership without claiming cleanup proof; `observe`,
    `disarm_drop` (no-op) and terminal release/abandonment paths are
    implemented and exercised through the accepted registry settle,
    quarantine, reclaimer and abandonment flow. `OwnedHandle` has a
    documented `unsafe impl Send` for unique cross-thread ownership.
  - Pre-creation ownership: `WindowsOwnershipRegistry` reserves through
    the accepted registry before creation and exposes caller-visible
    `status_for_dispatch` lookup. `PreCreationOwnership::arm_process_output_slot`
    hands ownership to `ArmedProcessOutputSlot`, which owns zeroed
    `PROCESS_INFORMATION` storage for future API outputs.
    `publish_success` commits process/thread handles and post-create status
    infallibly without allocation/validation/callback/test hooks;
    `fail_no_spawn` ignores undefined failure outputs completely and rolls
    back the reservation. Unwind before publication rolls back as no-spawn
    via the reservation's own `Drop`; unwind after publication deposits
    the actual lease into registry quarantine/failure without closing
    handles. `CreateProcessW` is not called in this slice.
  - Tests use real disposable Windows event handles, inspect open/closed
    state with `GetHandleInformation`, and use deterministic test seams for
    panic before/after publication and close-attempt accounting.
- Verification (native Windows, existing Cargo cache):
  - Focused native ownership tests
    (`cargo test --manifest-path ai/Cargo.toml --lib exec::windows --
    --test-threads=1`): **10 passed / 0 failed**.
  - Neutral custody contract tests (`--lib custody::tests --
    --test-threads=1`): **20 passed / 0 failed**.
  - AI library (`--lib -- --test-threads=1`): **412 passed / 0 failed**.
  - `se1_shell`: **44 passed / 0 failed** (pre-existing unrelated
    `unused_must_use` warnings in that test target).
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed
    (same pre-existing unrelated test warnings).
  - `git diff --check`: clean.
  - Shared custody code was not modified, so affected Unix custody
    regressions were not required by scope; no new dependency or manifest
    change was made.
- CI: no CI run ID. The existing workflow exposes only `scope=unix-dev`
  and `scope=full`; there is no suitable focused Windows scope. The full
  cross-platform matrix was not dispatched because no shared change
  warrants it, per the assignment.
- Remaining obligations for SE2b.1b: replace the placeholder Windows
  `attempt` with real native process supervision — suspended
  `CreateProcessW` using absolute application/cwd, mutable command line,
  explicit Unicode environment, correctly sized `STARTUPINFOEXW` and
  restricted handle list with only stdin-read and merged stdout/stderr
  write inheritable; private unnamed non-inheritable kill-on-close Job
  Object with no breakaway flag and fail-closed nesting/assignment; separate
  assignment and resume state with the pinned `ResumeThread` table;
  pre-launch/post-create/pre-resume cancellation and deadline safepoints;
  unified cleanup and Windows proof requiring signaled leader plus fresh
  successful `ActiveProcesses == 0` query plus settled reader/closed
  handles; transient query, ownership-loss, panic/deposit/quarantine and
  deterministic native tests. Named-pipe/overlapped reader owns SE2b.1c;
  combined process/reader supervision owns SE2b.1d; full custody
  integration, resource-stability baselines and SE2b-R1 terminal-retention
  accounting own SE2b.1e. Host enablement gates (including reverse handle
  inheritance and named-pipe security/endpoint verification) remain as
  recorded in the addendum.
- Left over: CI limitation above; independent evaluation of the
  implementation revision pending; later supervision slices intentionally
  not implemented.

## Task record

- Agent: Pi
- Started: 2026-12-20 15:20:42 +0800
- Completed: 2026-12-20 15:27:46 +0800

## Original prompt

before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else

# SE2b.1a — Windows Ownership Foundation

## Objective

Establish the native Windows resource-ownership foundation for subsequent process supervision and overlapped reader implementation.

This is the first of five independently evaluated Windows supervision milestones.

Implement ownership primitives only. Do not implement process launching, Job Object supervision or overlapped reading yet.

## Repository and baseline

- Repository: `C:\Users\ncode\scripts\gev`
- Base branch: `shell-execution`
- Accepted SE2b.0 implementation: `aa942bac220763c241094c499c28b3982f082285`
- Documentation closeout: `07dfa6c`

Verify that both accepted revisions are ancestors of the consolidated baseline.

Record exact HEAD and create branch `feat/se2b1a-windows-ownership`.

## Required references

- `C:\Users\ncode\Downloads\SE0-FINAL-AMENDED-SPECIFICATION.md`
- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-Pi.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/feat-se2b0-custody-extraction-1220-1120.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`

Codex's reviewed amendments supersede conflicting recommendations in the original Windows design.

## A. Specification addendum

Create `docs/SE2B1-IMPLEMENTATION-SPEC.md`.

Record the reviewed decisions covering:

- Process creation and durable pre-creation ownership.
- Assignment and resume state separation.
- Cancellation and deadline precedence.
- Windows cleanup proof.
- Restricted handle inheritance and reverse-inheritance host gates.
- Named-pipe security and endpoint verification.
- Stable overlapped I/O ownership.
- Independent process and reader settlement.
- Bounded observation, cleanup and drain policies.
- Terminal-retention accounting obligation SE2b-R1.

Preserve the reviewed requirements rather than introducing another architecture proposal.

Record the five implementation slices:

- 1a: Ownership foundation.
- 1b: Process supervision.
- 1c: Overlapped reader.
- 1d: Combined supervision.
- 1e: Custody integration and resource stability.

## B. Native ownership primitives

Implement the minimum private Windows resource types needed by the subsequent slices.

Required:

- Exact ownership of valid native handles.
- Correct distinction between null and INVALID_HANDLE_VALUE according to each acquisition API.
- Explicit ownership transfer without copying resource owners.
- Exactly-once close for safely disposable handles.
- Explicit distinction between ordinary disposable resources and resources requiring confirmed settlement.
- Panic-safe acquisition and transfer.
- No hidden destructive cleanup through Drop.
- Compatibility with the accepted LeaseOwner and custody backend contract.

Establish the pre-creation ownership mechanism required by Codex's design:

- Registry reservation and caller-accessible dispatch lookup before process creation.
- Armed ownership slot for future process/thread API outputs.
- Infallible ownership publication after successful creation.
- Failure outputs never interpreted as valid resources.

Test the ownership mechanism without calling CreateProcessW in this milestone.

Do not build a general Windows resource-management framework. Introduce only primitives justified by the reviewed design.

## C. Tests

Use native Windows tests to establish:

- Valid handle acquisition and release.
- Invalid-handle rejection.
- Ownership transfer.
- Exactly-once disposal.
- Panic before and after ownership publication.
- No destructive cleanup of unresolved resource owners.
- Reservation rollback when no resource was acquired.
- Preservation of accountable ownership after simulated acquisition success.

Use real disposable Windows handles where appropriate and deterministic fault seams for ownership transitions.

## D. Verification

Run:

- New focused native Windows ownership tests.
- Neutral custody contract tests.
- AI library compilation and relevant regression tests.
- `git diff --check`.

Use the existing Windows Cargo cache.

If shared custody code changes, run the affected Unix custody regressions using the native WSL ext4 cache.

Dispatch focused Windows CI if an existing suitable workflow scope is available. Otherwise record the limitation; do not redesign CI merely for this slice.

Do not dispatch the full cross-platform matrix unless a shared change warrants it.

## Deliverables

Archive the task record with:

- Exact baseline and implementation SHA.
- Specification addendum location.
- Ownership primitives and their guarantees.
- Native test results.
- CI run ID, if applicable.
- Remaining obligations for SE2b.1b.

Commit and push unmerged for focused independent evaluation.

## Scope restrictions

- No CreateProcessW implementation.
- No Job Object supervision.
- No named-pipe implementation.
- No overlapped I/O implementation.
- No output collector or drain integration.
- No Windows shell transport.
- No Session changes.
- No host enablement.
- No new dependencies.
- No unrelated refactoring.

Stop after the ownership foundation is implemented and verified.

## Requirements checklist

- [x] Verify accepted revisions are ancestors of baseline; record exact HEAD; create branch `feat/se2b1a-windows-ownership`.
  - Baseline HEAD `07dfa6cf65b281ef5223e79cd3a82c670ed9f6d5`; `aa942ba` and `07dfa6c` both ancestors.
- [x] Read required references and reconcile Codex amendments.
- [x] Add reviewed specification addendum `docs/SE2B1-IMPLEMENTATION-SPEC.md` with five slices and SE2b-R1.
- [x] Implement minimum native Windows ownership primitives with explicit transfer, exactly-once close, panic safety, no Drop cleanup, custody compatibility.
- [x] Implement pre-creation reservation/dispatch lookup and armed ownership publication seam without CreateProcessW.
- [x] Add native Windows ownership tests for all required cases.
- [x] Run verification (Windows ownership tests, custody contract tests, AI library compile/regressions, `git diff --check`, Unix regressions if shared custody changes).
- [x] Dispatch focused Windows CI if suitable scope exists; otherwise record limitation.
  - No suitable focused Windows workflow scope exists; full matrix not dispatched; recorded in report.
- [x] Archive task record with baseline/implementation SHA, spec location, guarantees, test results, CI ID, remaining SE2b.1b obligations.
- [x] Commit and push unmerged.

## Plan / log

- 2026-12-20 15:20 +0800: Task record created before any repository action; baseline verified and branch created.
- Read required references, including Codex review amendments P1-P4, R1-R4, H1-H2 and SE2b-R1 obligation.
- Added reviewed addendum, native Windows ownership module and 10 focused native tests.
- Local verification passed: 10 ownership tests, 20 neutral custody tests, 412 AI lib tests, 44 `se1_shell` tests, `cargo check --all-targets`, `git diff --check`. Shared custody code was not modified; no Unix regressions required by scope.
- CI: existing workflow has only `scope=unix-dev` and `scope=full`; no focused Windows scope exists, and full matrix was not dispatched because no shared change warrants it. Limitation recorded.
