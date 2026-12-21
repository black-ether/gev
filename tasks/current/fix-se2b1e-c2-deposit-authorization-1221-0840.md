# fix: SE2b.1e-C2 Deposit Authorization and Defensive Retention

- Agent: Pi
- Started: 2026-12-21 08:40 +0800
- Completed: (pending)

## Original prompt

# SE2b.1e-C2 — Deposit Authorization and Defensive Retention

## Objective

Close Hana's B4 and B5 without introducing another unaccounted retention mechanism.

Preserve the accepted B1–B3 corrections and all previously accepted custody and supervision guarantees.

## Baseline

Branch: `feat/se2b1e-registered-custody`

Evaluated implementation:
`251fa8a908e6dbb77b8f2b34af5ab4d5a7daeefa`

Archive-only head: `82d59c8`

## Required reference

`C:\Users\ncode\scripts\gev-docs\SE2B1E-C1-E1-EVALUATION-HANA.md`

Read B4, B5 and the deposit-handle lifecycle findings completely.

Use the existing context packet only for source navigation.

## A. Reproduce both blockers

Add Hana's counterexamples before modifying production behaviour:

- Repeated late deposits after empty rollback at capacity one.
- Duplicate residual deposits overwriting quarantine.
- Duplicate successful deposits releasing a charge over terminal retained ownership.

Assert actual ownership, capacity, diagnostic visibility, disposal counts and shutdown outcomes.

## B. Establish the deposit authorization contract

Before editing, establish the complete lifecycle of deposit authority.

Distinguish:

- Reservation.
- Unused deposit capability.
- Authorized resource acquisition.
- Outstanding ownership obligation.
- In-flight transfer.
- Completed transfer.
- Confirmed empty rollback.
- Invalid or repeated transfer.

Determine whether the existing Clone + &self interface permits invalid ownership transitions that should instead be prevented structurally.

Prefer single-consumption ownership authority, or an equivalent enforced state transition, over additional defensive collections.

Preserve legitimate reader emergency links and existing Windows and Unix ownership transfers.

Do not make unused capabilities permanently consume capacity.

## C. Close B4

Eliminate uncharged, invisible missing-entry retention.

Prevent legitimate resource-bearing transfers from losing their registered destination.

Audit the defensive path for caller-contract violations separately.

Any unexpected retained ownership must remain visible and attributable, and admission and shutdown must fail closed.

Do not claim that retroactively counting unauthorized resources establishes the original hard capacity bound.

Explain how valid acquisition and transfer paths enforce the bound by construction.

No unbounded emergency vector, silent forget, unsafe destruction or automatic abandonment.

## D. Close B5

Enforce valid deposit claims according to the current ownership state.

A repeated or invalid claim must not:

- Reset existing ownership to Depositing.
- Overwrite quarantine.
- Replace a terminal retained owner.
- Release an existing capacity charge.
- Repeat unsafe disposal.
- Fabricate successful reclamation.

Cover sequential and concurrent duplicate claims, including cloned capabilities.

Preserve exactly-once transfer and original panic evidence.

## E. Preserve accepted behaviour

Preserve:

- B1–B3 closure.
- Empty reservation rollback.
- Late authorized deposit.
- Abandonment during deposit.
- Report eviction independence.
- H1/H2 barrier semantics.
- Process-lifetime Windows registry.
- Independent process and reader settlement.
- Cleanup attempt accounting.
- Existing capacity limits and lock order.

Document the deposit-handle Drop lock constraint identified by Hana.

Do not address unrelated deferred findings.

## F. Verification

Run:

- New B4/B5 deterministic regressions.
- Existing B1–B3 regressions.
- Complete neutral custody suite.
- Windows focused supervision.
- Windows AI library and SE1.
- Affected Unix supervision and custody regressions on WSL ext4.
- H1/H2 regressions.
- AI all-targets check.
- Changed-file formatting and Git diff checks.

No separate native stability campaign or full CI dispatch.

## Deliverable

Archive the exact corrected revision, before/after counterexamples, deposit authorization lifecycle, capacity enforcement argument, defensive-path limitations and regression evidence.

Explicitly explain why the correction cannot recreate B4 or B5 through another ownership transition.

Commit and push the existing implementation branch unmerged.

Stop after verification.

## Requirements checklist

- [ ] Add B4/B5 counterexample regressions before production changes and reproduce failures
- [ ] Establish deposit authorization lifecycle and structural single-consumption/enforced claim transitions
- [ ] Close B4: visible, attributable, fail-closed retained ownership; no uncharged/entryless retention
- [ ] Close B5: state-guarded claims; preserve quarantine/retained owners, charge, panic evidence and exactly-once transfer
- [ ] Preserve B1–B3, empty rollback, late deposit, abandonment, eviction, H1/H2, Windows registry, independent settlement, capacity, lock order
- [ ] Document deposit-handle Drop lock constraint
- [ ] Run required Windows, WSL ext4, H1/H2, all-targets, formatting and diff verification
- [ ] Archive exact revisions, lifecycle, capacity/defensive arguments and evidence; commit and push unmerged

## Plan

1. Add deterministic B4/B5 regressions covering repeated late deposits after empty rollback, duplicate residual quarantine, duplicate reclaimed terminal retention, and concurrent cloned duplicate claims; run failing baseline.
2. Make deposit capability single-consumption and enforce state-guarded claim from Active/AwaitingDeposit; retain rejected owners in visible charged entries with diagnostics, without overwriting existing ownership.
3. Update terminal missing-entry retention to resurrect/charge entries; document Drop lock constraint and adapt Windows/Unix call sites.
4. Run full required verification, format changed lines, archive and push unmerged.
