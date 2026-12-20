# fix-backend-hook-panic-safety

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 12:36:30 +0800
- Completed: pending

## Report

- Outcome: in progress.
- Baseline reproduction evidence: pending.
- Corrective implementation SHA: pending.
- Backend hook audit and ownership rationale: pending.
- Regression results: pending.
- CI run IDs: pending.
- Remaining limitations: pending.

## Original prompt (verbatim)

# SE2b.0-C1 — Backend Hook Panic Safety

## Objective

Close the single blocking defect identified by Hana in SE2b.0-E1.

Preserve the accepted extraction architecture, Unix behavioural equivalence and residual-resource model.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b0-custody-extraction`
- Original baseline: `8903080ed10e1bab3fe6e17539b7216bc4008f1d`
- Evaluated implementation: `67b25cdac22b622c8687ee8434b1c12ab449f85f`
- Documentation closeout: `41e3bac`

Continue on the existing implementation branch.

## Required references

- "C:\Users\ncode\Downloads\SE2B0-E1-EVALUATION-HANA.md"
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`, section 5.
- `docs/SE2B1-DESIGN-Pi.md`
- `tasks/archive/feat-se2b0-custody-extraction-1220-1120.md` L1-L77
- `tasks/archive/fix-se2h2-abandonment-concurrency-1220-1029.md` L1-L90
- `tasks/archive/fix-se2h1-custody-hardening-1220-0152.md` L1-L63

## A. Reproduce B1

Reproduce Hana's observation-panic defect using a neutral backend with unresolved resource ownership.

Demonstrate that the evaluated implementation:

- Drops the actual unresolved lease during unwinding.
- Leaves quarantine empty.
- Publishes a misleading retention report.

Add an equivalent disarming-panic probe.

## B. Correct backend hook ownership

Audit all backend hook call sites, including:

- `settle`
- `finish_unwound`
- `reclaim_abandon`
- `transfer`
- `quarantine_failed`
- `quarantine_lease`
- Terminal release and disposal paths.

Protect observation and disarming without surrendering accountable ownership of the actual lease.

Required invariants:

- A panic cannot silently destroy or lose an unresolved lease.
- Recovery must not depend on successfully invoking the same hook that just panicked.
- An undisarmed or partially disarmed lease cannot trigger hidden destructive cleanup during unwind.
- Quarantine retains the actual resource owner.
- Published reports accurately describe retained ownership and established facts.
- Unknown facts remain unknown.
- No backend hook executes under registry locks.
- Preserve original panic information and counted cleanup-attempt semantics.
- No automatic abandonment.
- No stale publication over a barrier-releasing terminal report.

Do not merely add catch_unwind around a closure that already owns the lease by value. That may catch the panic after the lease has been destroyed.

Establish continuous ownership across the protected operation and recovery path.

If safe retention requires a narrowly revised private backend ownership interface, document and justify it. Do not change the shared public Session contract.

## C. Audit terminal release and disposal

Review:

- `release_reclaimed`
- `release_ownership_lost`
- `dispose_abandoned`

Distinguish already-proven settlement from unresolved resource ownership.

A panic during terminal disposal must not:

- Reopen a released barrier.
- Rewrite terminal evidence.
- Initiate duplicate disposal.
- Silently free memory still referenced by pending operations.
- Destroy the only recoverable owner of residual resources.

Address Hana's non-blocking disposal-panic finding where possible within the same narrow correction.

Document the exact guarantees and remaining backend obligations. Catching a panic is not itself proof of safe resource disposal.

## D. Clarify backend disposition semantics

Document explicitly:

- `Unresolved` permits automatic retry.
- `OwnershipLost` with residual ownership is retained but not automatically retried.
- `Quarantined` requires explicit recorded abandonment for release under the current policy.
- A backend may use `Unresolved` for safely recoverable residual resources while permanently disabling operations against an independently lost identity.
- A retry must never repeat already-settled process cleanup or retarget a lost process identity.

No new disposition or scheduling redesign is required.

## E. Regression tests

Add deterministic neutral regressions for:

1. Observation panic with unresolved ownership.
2. Disarming panic with unresolved ownership.
3. Recovery without repeating the failing hook.
4. Actual lease retention and truthful publication.
5. Recorded abandonment and exactly-once disposal after hook failure.
6. Terminal disposal panic, where applicable.
7. Independent process and reader settlement remaining valid.

Assert resource ownership, quarantine contents, cleanup/drop counters, report evidence and barrier state. Do not rely solely on the absence of a propagated panic.

## F. Verification

Use the existing native WSL ext4 Cargo cache.

Run:

- New targeted panic-safety regressions.
- All neutral custody contract tests.
- AI library tests.
- SE1 shell tests.
- SE2a.3 Unix integration tests.
- SE2-H2 watchdog regressions.
- Windows neutral custody tests and compilation checks.
- AI all-targets regression suite once at the final revision.

Dispatch focused Unix CI and full CI at the exact corrective implementation SHA. Record run IDs without prolonged polling.

The previous green CI runs apply to 67b25cd, not the corrected revision.

## Deliverables

Complete and archive a corrective task record containing:

- Baseline reproduction evidence.
- Corrective implementation SHA.
- Backend hook audit and ownership rationale.
- Regression results.
- CI run IDs.
- Any remaining limitations.

Commit and push unmerged for focused independent evaluation.

## Scope restrictions

- No registry redesign.
- No Windows process implementation.
- No Windows transport.
- No Session redesign.
- No new dependencies.
- No production host enablement.
- No unrelated refactoring.

SE2b.1 remains blocked until B1 receives independent acceptance.

## Requirements checklist

- [ ] Reproduce B1 observation-panic defect at 67b25cd with neutral unresolved lease and disarming-panic probe
- [ ] Protect all backend hook call sites with continuous lease ownership and truthful publication
- [ ] Audit terminal release/disposal panic guarantees and remaining backend obligations
- [ ] Document backend disposition semantics explicitly
- [ ] Add deterministic neutral regressions (items 1-7)
- [ ] Native WSL ext4 verification suites and Windows checks + AI all-targets
- [ ] Dispatch focused Unix CI and full CI at exact corrective implementation SHA; record run IDs
- [ ] Complete/archive task record, commit and push unmerged
