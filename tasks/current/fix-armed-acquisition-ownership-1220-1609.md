# SE2b.1a-C1 — Armed Acquisition Ownership Correction

## Task record

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 16:09:32 +0800
- Completed: TBD

## Original prompt

# SE2b.1a-C1 — Armed Acquisition Ownership Correction

## Objective

Close B1 from Hana's SE2b.1a-E1 evaluation.

Preserve the accepted specification, native handle primitives and shared custody architecture.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1a-windows-ownership`
- Baseline: `07dfa6cf65b281ef5223e79cd3a82c670ed9f6d5`
- Evaluated implementation: `2a7ae1d05b39e15cee12a0e8f8530f0492c62485`
- Documentation closeout: `2dda38b`

Continue on the existing branch.

## Required references

- "C:\Users\ncode\Downloads\SE2B1A-E1-EVALUATION-HANA.md"
- `docs/SE2B1-IMPLEMENTATION-SPEC.md`, particularly §1.1.
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/feat-se2b1a-windows-ownership-1220-1520.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`

## A. Reproduce B1

Inspect the existing regression:

`panic_before_publication_rolls_back_without_closing_outputs`

Establish that unwinding after simulated successful acquisition currently:

- Removes the registry reservation.
- Removes dispatch lookup.
- Leaves actual native handles open.
- Loses accountable resource ownership.

Record the baseline evidence.

Replace the incorrect regression expectation.

## B. Correct armed acquisition ownership

Establish an explicit acquisition-state boundary that distinguishes:

- Acquisition not attempted.
- Acquisition attempted, outcome unknown.
- Confirmed acquisition failure.
- Confirmed acquisition success.
- Published ownership.

Required invariants:

- Once acquisition may have occurred, implicit unwinding cannot remove the custody record as no-spawn.
- Confirmed successful acquisition must retain the actual handles across every subsequent unwind.
- Dispatch lookup remains available even when no custody token reaches the caller.
- Explicit confirmed no-spawn failure permits rollback.
- Undefined API failure outputs are never adopted, closed or treated as valid handles.
- Panic before acquisition does not fabricate resource ownership.
- Unknown acquisition outcomes remain explicitly unknown.
- No hidden destructive cleanup.
- No automatic abandonment.

Prefer encapsulating acquisition and success recording within one protected operation, so the subsequent CreateProcessW integration cannot accidentally insert a fallible operation between successful acquisition and accountable ownership.

Do not merely preserve an empty registry entry while losing the actual acquired handles.

Do not infer acquisition success from nonzero output fields.

Keep this correction private to the Windows ownership foundation wherever possible.

## C. Regression tests

Use real disposable Windows handles and deterministic simulated acquisition seams.

Cover:

1. Panic before arming.
2. Panic after arming but before acquisition.
3. Explicit acquisition failure with undefined output fields.
4. Unknown acquisition outcome.
5. Panic after confirmed successful acquisition but before normal publication.
6. Panic after publication.
7. Dispatch lookup and outstanding custody after unwind.
8. Actual acquired handles retained in quarantine.
9. Explicit recorded abandonment followed by exactly-once handle disposal.

Assert actual ownership, handle validity, close-attempt counts, registry state and truthful reports.

Ensure the regression for B1 fails against the original implementation and passes against the correction.

## D. Verification

Run on native Windows:

- All Windows ownership tests.
- All neutral custody tests.
- AI library tests.
- SE1 shell regressions.
- AI all-targets compilation check.
- `git diff --check`.

If shared custody code changes, run affected Unix regressions using the native WSL ext4 cache.

No full CI dispatch is required if the correction remains Windows-private.

## Deliverables

Archive a corrective task record containing:

- Baseline reproduction.
- Corrective implementation SHA.
- Acquisition-state and ownership rationale.
- Native regression evidence.
- Remaining limitations.
- Exact archive path.

Commit and push unmerged for focused independent evaluation.

## Scope restrictions

- No CreateProcessW implementation.
- No Job Object supervision.
- No named pipes or overlapped I/O.
- No registry redesign.
- No new dependencies.
- No host enablement.
- No unrelated refactoring.

Stop after B1 is corrected and verified.

## Requirements checklist

- [ ] Reproduce B1 baseline and record evidence.
- [ ] Implement explicit acquisition-state boundary and ownership correction.
- [ ] Replace incorrect regression expectation.
- [ ] Add regressions covering items 1-9.
- [ ] Prove B1 regression fails at baseline and passes after correction.
- [ ] Verify native Windows ownership, neutral custody, AI lib, se1_shell, all-targets check, git diff --check.
- [ ] Archive task record with required evidence and correct implementation SHA.
- [ ] Commit and push unmerged.

## Plan / log

- 2026-12-20 16:09 +0800: Task record created before repository changes.
