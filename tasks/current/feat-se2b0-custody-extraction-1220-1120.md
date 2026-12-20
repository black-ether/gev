# feat-se2b0-custody-extraction

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 11:20:38 +0800
- Completed: TBD
- Branch: `feat/se2b0-custody-extraction`
- Baseline branch: `shell-execution`
- Baseline HEAD: `8903080ed10e1bab3fe6e17539b7216bc4008f1d`
- Accepted SE2-H2 implementation: `0568786d5ef64a3a9397304dd0862b65bcc18a19`
- SE2-H2 documentation closeout: `4f7dd64`
- Accepted SE2-H1 implementation: `f5a2736c827957161502f40c22928f2e2291e107`

## Report

TBD

## Original prompt (verbatim)

# SE2b.0 — Platform-Neutral Custody Registry Extraction

## Objective

Extract the accepted Unix custody registry into a platform-neutral implementation suitable for subsequent Windows integration.

Preserve existing Unix behaviour and all accepted shared-contract invariants.

This is a structural extraction, not a new executor architecture.

## Repository and baseline

- Repository: `C:\Users\ncode\scripts\gev`
- Base branch: `shell-execution`
- Accepted SE2-H2 implementation: `0568786d5ef64a3a9397304dd0862b65bcc18a19`
- SE2-H2 documentation closeout: `4f7dd64`
- Accepted SE2-H1 implementation: `f5a2736c827957161502f40c22928f2e2291e107`

Verify that the consolidated branch contains all accepted revisions. Record its exact HEAD before starting.

Create a dedicated SE2b.0 implementation branch.

## Required references

- `C:\Users\ncode\Downloads\SE0-FINAL-AMENDED-SPECIFICATION.md`
- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md`
- `C:\Users\ncode\Downloads\SE2A3-C2-E1-EVALUATION-HANA\SE2A3-C2-E1-EVALUATION-HANA.md`
- `docs/SE2B1-DESIGN-Pi.md`
- `"docs/SE2B1-DESIGN-EVALUATION-CODEX.md` — particularly section 5, extraction acceptance checklist.
- `C:\Users\ncode\Downloads\SE2H2-E1-EVALUATION-HANA.md`
- `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
- `tasks/archive/fix-se2a3-c2-corrections-1220-0043.md` L1-L50
- `tasks/archive/fix-se2h1-custody-hardening-1220-0152.md` L1-L63
- `tasks/archive/fix-se2h2-abandonment-concurrency-1220-1029.md` L1-L90

The three design/evaluation documents without absolute paths are supplied with this assignment. Verify their actual locations. Do not substitute assumptions for missing references.

## A. Establish the extraction boundary

Inspect the accepted registry in `ai/src/exec/unix.rs`.

Identify and extract platform-neutral machinery into `ai/src/exec/custody.rs`:

- Registry entries and dispatch lookup.
- Reservation, admission and rollback.
- Custody phase transitions.
- Lease transfer and quarantine.
- Reclaimer scheduling and lifetime.
- Shutdown and cancellation coordination.
- Report publication and attempt accounting.
- Holder acknowledgment and bounded eviction.
- Explicit abandonment.

Keep Unix-specific ownership, process enumeration, signal delivery, reaping and cleanup proof in the Unix backend.

Preserve existing public Unix paths and test seams through source-compatible wrappers where necessary.

## B. Backend contract

Do not implement Pi's original two-method backend interface unchanged. Incorporate Codex's section 5 amendments.

The backend boundary must distinguish:

- Confirmed reclamation.
- Retryable unresolved ownership.
- Lost ownership.
- Quarantined residual ownership.

The shared core controls public custody phases. A backend attempt finishing is not proof of reclamation.

Provide:

- Truthful evidence and residual lease ownership.
- Observation of already-established facts without initiating cleanup.
- Explicit safe release after confirmed reclamation.
- Separate disposal after recorded abandonment.
- Panic-safe transfer and retention of the actual lease.

Use static adapter functions or appropriate Send/Sync bounds.

The interface must be capable of retaining independently unresolved resources in a future Windows lease without forcing a process-only interpretation.

Do not introduce Windows-specific fields or speculative Windows implementations.

## C. Preserve accepted invariants

The following are mandatory regression obligations.

### Admission and identity

- Global DispatchId mapping and separate opaque CustodyId.
- Duplicate refusal.
- Reclaimer startup and reservation before resource creation.
- Atomic admission closure.
- Rollback only for genuine no-resource failures.

### Ownership and transfer

- Exactly one accountable lease owner.
- Cleaning published before reclaimer wakeup.
- Failed transfer returns or quarantines the actual lease.
- No hidden cleanup or untracked reclamation thread.
- No cleanup, blocking I/O or external callback under registry locks.
- Preserve H2 lock ordering and terminal-publication serialization.

### Panic and evidence

- Preserve original panic handling and counted emergency attempts.
- Preserve historical errors and truthful unknowns.
- Quarantine retains actual residual ownership.
- No stale publication after barrier-releasing settlement.
- No retroactive rewriting of delivered execution results.

### Retention and acknowledgment

- Preserve configured capacity and saturating 2× report limit.
- Eviction only for eligible released, holder-acknowledged reports.
- No producer acknowledgment.
- No early acknowledgment.
- Preserve SE2-H1 settled-watch idempotence.
- Preserve SE2-H2 repeated-abandonment behaviour.

### Shutdown and abandonment

- Close admission atomically before cancelling active controls.
- Preserve checked deadline handling.
- Failed and OwnershipLost remain Outstanding.
- Only Reclaimed or recorded Abandoned release the barrier.
- Preserve existing final-attempt policy.
- Record abandonment before disposal.
- Repeated abandonment returns unchanged evidence without another cleanup attempt.

### Reclaimer lifetime and fairness

- One tracked reclaimer per registry.
- Preserve 750 ms attempt budget and 250 ms retry interval.
- Preserve queue rotation and fairness.
- Preserve registry lifetime beyond executor-facade loss.
- Preserve eventual idle exit after settlement.
- Preserve documented permanent-retention limitation.

## D. Implementation discipline

Use distinct commits for:

1. Platform-neutral types and backend boundary.
2. Registry extraction and Unix adapter.
3. Neutral contract tests and compatibility verification.

Keep behaviour changes out of the extraction.

If a previously unknown correctness defect requires a semantic correction, stop and report it separately. Do not conceal it within a mechanical refactor.

Do not extract progress mailboxes or integrate collectors in this milestone. Neutral drain-accounting extraction may remain deferred to SE2b.1.

## E. Verification

Run focused tests after each structural checkpoint.

Add platform-neutral tests where practical for:

- Admission and shutdown races.
- Lease transfer failure.
- Panic quarantine.
- Terminal publication and acknowledgment.
- Capacity and eviction.
- Reclaimer fairness and lifetime.
- Recorded abandonment and single disposal.

Retain and rerun all existing H2 watchdog regressions.

Final native WSL ext4 verification:

- AI library tests.
- `se1_shell`.
- All `se2a1_unix` integration targets.
- `se2a2_unix`.
- `se2a3_unix`.
- `se2h2_unix`.
- Broader AI all-target regression suite.
- Diff and applicable compiler/lint checks.

Reuse the existing native WSL Cargo cache.

Dispatch focused Unix CI and full CI at the exact final implementation revision. Record run IDs without prolonged polling.

## F. Deliverables

Complete and archive the task record with:

- Exact baseline and implementation SHAs.
- File-level extraction summary.
- Final backend interface and ownership rationale.
- Mapping from previous registry functions to extracted functions.
- Accepted-invariant preservation table.
- Local test results and CI run IDs.
- Any behavioural difference, limitation or unresolved question.

Commit and push unmerged for independent extraction evaluation.

## Scope restrictions

- No Windows process implementation.
- No Windows shell transport.
- No Session redesign.
- No shared public-contract changes.
- No production host enablement.
- No new dependencies.
- No unrelated refactoring.

SE2b.1 must start from an independently accepted SE2b.0 baseline.

## Requirements checklist

- [ ] Verify baseline HEAD and accepted revisions ancestry; create dedicated branch
- [ ] Commit 1: platform-neutral types and backend boundary
- [ ] Commit 2: registry extraction and Unix adapter
- [ ] Commit 3: neutral contract tests and compatibility verification
- [ ] Verify all accepted invariants and existing H2 regressions
- [ ] Native WSL ext4 final verification suites and lint/diff checks
- [ ] Dispatch focused Unix CI and full CI at exact final implementation revision
- [ ] Complete/archive task record, push unmerged, report SHAs and preservation table
