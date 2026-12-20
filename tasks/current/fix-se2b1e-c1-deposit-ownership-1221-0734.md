# fix-se2b1e-c1-deposit-ownership

- Agent: Pi
- Started: 2026-12-21 07:34 +0800
- Completed: (pending)

## Original prompt

# SE2b.1e-C1 — Late and In-flight Deposit Ownership Correction

## Objective

Close Hana's B1–B3 blockers without redesigning the accepted registered custody architecture.

Resolve the missing ownership obligation at the boundary between reservation, external lease ownership, deposit publication, abandonment, rollback and eviction.

## Baseline

Branch: `feat/se2b1e-registered-custody`

Evaluated implementation:

`7869a2732c964987834383959ddab4226afc23d3`

Archive-only commit: `e24e3c0`

Verify ancestry and current branch before editing.

## Required context

Read:

`C:\Users\ncode\scripts\gev-docs\SE2B1E-E1-EVALUATION-HANA.md`

Resolve its actual location within gev-docs if necessary.

Read B1–B3 completely, together with the applicable accounting and concurrency findings.

Use `SE2B1E-CONTEXT-PACKET.md` only for source navigation and authoritative contract references.

Do not reread historical implementation reports unless resolving a concrete gap.

## A. Reproduce the blockers

Add focused platform-neutral regressions before modifying production behaviour.

### B1 — Abandonment before late deposit

At capacity one:

- Reserve a dispatch.
- Establish an outstanding deposit ownership obligation.
- Exercise the post-fork reservation-drop path.
- Abandon before the actual lease is deposited.
- Attempt another admission.
- Inspect resource and shutdown reporting.

The second admission must be refused while the first ownership obligation remains.

Shutdown must not report Drained.

Late deposit must preserve actual ownership and release capacity only when authorized by the accepted settlement and disposal contract.

### B2 — Acknowledgement and eviction before late deposit

Extend the preceding case with:

- Holder acknowledgement.
- Ordinary report-retention pressure.
- Attempted eviction.
- Late deposit.

Verify the dispatch association and actual owner destination remain valid.

No orphaned entry, panic, forgotten lease or unaccounted retention.

### B3 — Rollback racing in-flight deposit

Use deterministic synchronization to pause deposit processing before final publication.

Race the paused deposit against:

- cancel_no_spawn.
- Applicable reservation Drop.
- Admission.
- Shutdown observation.

Cover both reclaimed and retained deposit outcomes.

Rollback must not remove an entry with an outstanding or in-flight ownership obligation.

Do not rely on sleep-based race reproduction.

## B. Correct the ownership state

Introduce an explicit representation of outstanding deposit ownership obligations.

Choose the smallest state representation consistent with the actual source and accepted contract.

Requirements:

- Charge persists while an actual owner may still arrive.
- Deposit claims and publication are synchronized with rollback, abandonment and eviction.
- In-flight backend observation or disposal cannot make the ownership obligation invisible.
- Abandonment may release the execution barrier but not an outstanding resource charge.
- Report eviction cannot remove the sole destination for a late deposit.
- Actual owner transfer remains exactly once.
- Dispatch association remains recoverable.
- No backend hook or blocking wait under registry locks.
- No new unbounded storage.
- No fabricated owner for unknown acquisition.

Audit when a deposit obligation begins and when it can be conclusively discharged.

A cloned deposit handle is not itself proof that native resources exist. Do not permanently charge genuinely empty reservations merely because an unused handle was created.

Preserve successful empty rollback and normal capacity reuse.

## C. Defensive terminal publication

Inspect finish_terminal and related entry lookup assumptions identified in B2.

Ensure no reachable late-publication path can panic and forget the sole actual owner.

Preserve original panic payloads and retained-resource diagnostics.

Do not mask ownership-accounting defects with a missing-entry fallback that silently leaks resources.

The primary guarantee must come from correct entry lifetime and ownership synchronization.

## D. Preserve accepted invariants

Do not change:

- One-charge-per-dispatch accounting.
- Aggregate capacity limits.
- Process-lifetime Windows registry.
- Independent execution barrier semantics.
- H1/H2 settlement and abandonment contracts.
- Windows process and reader supervision.
- Pinned reader storage.
- Existing cleanup budgets.
- Reclaimer attempt accounting.
- Native stability measurement methodology.

Keep production changes localized to the shared custody boundary and directly affected callers.

## E. Additional small corrections

Document that Windows registry shutdown is process-terminal, not per-session teardown.

Add the ReaderLease attachment invariant assertion if appropriate.

Record Hana's other non-blocking observations as deferred unless they directly affect the B1–B3 correction.

Do not expand this task into general custody refactoring.

## F. Verification

Run:

- New deterministic B1–B3 regressions.
- Complete neutral custody suite.
- Windows focused supervision suite.
- Windows AI library and SE1 regressions.
- Affected Unix custody and supervision regressions on WSL ext4.
- All accepted H1/H2 regressions.
- AI all-targets check.
- Changed-file formatting and Git diff checks.

Existing focused suites may execute their normal stability tests.

Do not initiate a separate five-campaign stability investigation unless the correction exposes a concrete native resource-accounting regression.

No full CI dispatch.

## Deliverable

Archive:

- Exact baseline and corrected revision.
- Before/after counterexamples.
- Ownership-state transition changes.
- Deposit claim and release conditions.
- Synchronization and lock-order explanation.
- Regression results.
- Remaining non-blocking observations.
- Context preparation assessment.

Commit and push the correction to the existing implementation branch, unmerged.

Stop after verification.

Target a narrow corrective round, not a redesign.

## Requirements checklist

- [ ] Add deterministic neutral B1/B2/B3 regressions before production changes
- [ ] Explicit deposit ownership obligation state and synchronization
- [ ] Defensive terminal publication without panic/forget
- [ ] Document Windows shutdown process-terminal contract; ReaderLease attach assertion
- [ ] Record deferred non-blocking observations
- [ ] Run required verification suites and formatting/diff checks
- [ ] Archive results, commit and push unmerged
