# SE2b.1a — Windows Ownership Foundation

## Task record

- Agent: Pi
- Started: 2026-12-20 15:20:42 +0800
- Completed: pending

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
- [ ] Dispatch focused Windows CI if suitable scope exists; otherwise record limitation.
- [ ] Archive task record with baseline/implementation SHA, spec location, guarantees, test results, CI ID, remaining SE2b.1b obligations.
- [ ] Commit and push unmerged.

## Plan / log

- 2026-12-20 15:20 +0800: Task record created before any repository action; baseline verified and branch created.
- Read required references, including Codex review amendments P1-P4, R1-R4, H1-H2 and SE2b-R1 obligation.
- Added reviewed addendum, native Windows ownership module and 10 focused native tests.
- Local verification passed: 10 ownership tests, 20 neutral custody tests, 412 AI lib tests, 44 `se1_shell` tests, `cargo check --all-targets`, `git diff --check`. Shared custody code was not modified; no Unix regressions required by scope.
- CI: existing workflow has only `scope=unix-dev` and `scope=full`; no focused Windows scope exists, and full matrix was not dispatched because no shared change warrants it. Limitation recorded.
