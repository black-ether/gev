# feat-se2b0-custody-extraction

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 11:20:38 +0800
- Completed: 2026-12-20 11:40:33 +0800

## Report

- Outcome: done (platform-neutral custody extraction implemented, locally
  verified, pushed unmerged; focused and full CI dispatched at the exact
  implementation revision, outcomes unverified here with no prolonged polling).
- Baseline and implementation SHAs:
  - Baseline `shell-execution` HEAD before branch creation:
    `8903080ed10e1bab3fe6e17539b7216bc4008f1d`.
  - Verified ancestors before editing: accepted SE2-H2 implementation
    `0568786d5ef64a3a9397304dd0862b65bcc18a19`, its documentation closeout
    `4f7dd64`, and accepted SE2-H1 implementation
    `f5a2736c827957161502f40c22928f2e2291e107`.
  - **Implementation revision: `67b25cdac22b622c8687ee8434b1c12ab449f85f`**
    (`20506f0` platform-neutral types and backend boundary; `3838596`
    registry extraction and Unix adapter; `67b25cd` neutral contract tests).
    This task-record archive commit is documentation-only after the
    implementation revision.
- What changed (file level):
  - `ai/src/exec/custody.rs` (new): platform-neutral registry entries and
    dispatch lookup, reservation/admission/rollback, phase transitions, lease
    transfer/quarantine, single tracked reclaimer scheduling/lifetime,
    shutdown/cancellation coordination, report publication and attempts,
    holder acknowledgment/bounded eviction, explicit recorded abandonment,
    neutral test seams, and 10 platform-neutral contract tests.
  - `ai/src/exec/mod.rs`: declares `pub(crate) mod custody;`.
  - `ai/src/exec/unix.rs`: removes the old embedded registry; adds the
    stateless `UnixBackend` adapter and source-compatible public wrappers
    (`CustodyRegistry`, `CustodyReservation`, `CUSTODY_REGISTRY_CAPACITY`);
    re-exports neutral registry seams through the existing
    `unix::test_seams` paths; keeps all Unix ownership, `/proc`/macOS
    enumeration, signals, reaping, `OwnedProcess` and
    `cleanup_owned_with_budget` proof in Unix. `settle_reservation` is now a
    thin adapter moving the actual `OwnedProcess` into the neutral core.
  - `tasks/archive/feat-se2b0-custody-extraction-1220-1120.md`: this record.
  - No Windows process/shell implementation, Session redesign, shared public
    contract change, production host enablement, new dependency, progress
    mailbox extraction, collector integration or drain-accounting extraction
    (latter deferred to SE2b.1).
- Final backend interface and ownership rationale:
  - `CustodyBackend: Send + Sync + 'static` with `type Lease: Send + 'static`;
    methods `attempt(&mut Lease, Duration) -> BackendAttempt`,
    `observe(&Lease) -> BackendObservation`,
    `disarm_drop(&mut Lease)`, `release_reclaimed(Lease)`,
    `release_ownership_lost(Lease)` and `dispose_abandoned(Lease)`.
  - `BackendDisposition` distinguishes `Reclaimed`, `Unresolved`,
    `OwnershipLost` and `Quarantined`; `BackendAttempt` carries truthful
    `leader_exit_known`, `live_members`, `last_error`, `historical_error` and
    `residual_ownership`. `BackendObservation` carries already-established
    `Reclaimed`/`OwnershipLost`/`Residual` facts plus residual ownership and
    is non-panicking/non-blocking; it never initiates cleanup.
  - The shared core selects every public `CustodyPhase`; a finishing backend
    attempt is not reclamation proof. The actual lease is borrowed by
    `attempt`, disarmed before registry custody, moved by value into transfer
    or quarantine (never copied), retained across panics, and consumed by an
    explicit terminal method. `release_reclaimed` is distinct from
    `dispose_abandoned`, which is only called after the core records
    `Abandoned`. `residual_ownership` lets a future lease retain independent
    unresolved resources (e.g. process/job plus reader) without process-only
    core assumptions.
- Mapping from previous `unix.rs` registry items to extracted items:
  - `EntryShared`/`EntryState`/`RegistryMap`/`ReclaimMsg`/`RegistryInner` ->
    same names in `custody.rs` (generic over `B` with `backend` plus
    `quarantine: HashMap<CustodyId, B::Lease>`).
  - `CustodyRegistry::{new, with_capacity, ensure_reclaimer, reserve, status,
    status_for_dispatch, outstanding, shutdown, abandon, try_direct_abandon,
    acknowledge}` -> generic `CustodyRegistry<B>` equivalents in `custody.rs`
    plus source-compatible Unix wrapper methods.
  - `finish_unwound`, `CustodyReservation::{mark_post_fork, deposit_handle,
    begin_cleanup_attempt, cancel_no_spawn, mark_reclaimed,
    mark_ownership_lost, transfer, quarantine_failed}`, `CustodyDeposit`,
    `CustodyReservation::drop` -> neutral `custody.rs` equivalents plus
    `CustodyReservation::settle` replacing the old `settle_reservation` body.
  - `PendingLease`, `reclaimer_main`, `ReclaimOutcome`, `reclaim_attempt`,
    `reclaim_abandon` -> same names in `custody.rs` over `B::Lease`; backend
    facts replace direct `OwnedProcess` field inspection in reclamation,
    abandonment, unwind and settlement. New helpers
    `RegistryInner::{quarantine_with_transition, dispose_after_terminal}`
    centralize serialized handoff/disposal.
  - Unix cleanup (`cleanup_owned`, `cleanup_owned_with_budget`, `OwnedProcess`,
    `group_live_members`, signals/reaping) stays in `unix.rs` and is exposed
    through `UnixBackend`; registry seams move to `custody::test_seams` and are
    re-exported through `unix::test_seams`.
- Accepted-invariant preservation:
  - Admission/identity: global `DispatchId` map + opaque `CustodyId`,
    duplicate refusal, pre-resource reclaimer startup/capacity, atomic
    shutdown closure/insertion under map lock, rollback only pre-resource.
    Neutral tests cover duplicate/rollback and 32-iteration closure race.
  - Ownership/transfer: one accountable lease; `Cleaning` published before
    transfer/wakeup; failed transfer returns/quarantines actual lease; no
    hidden cleanup/untracked thread; no cleanup/I/O/callback under locks;
    lock order `map -> entry -> quarantine` and H2 terminal-publication
    serialization retained (`quarantine_failed`, `try_direct_abandon`,
    reclaimer quarantine/abandon paths). H2 watchdog suite passes 7/7.
  - Panic/evidence: `catch_unwind` retains actual lease, counts attempts,
    preserves original error and historical errors, quarantines residual
    ownership before publishing failure, never overwrites barrier-releasing
    reports. Neutral tests cover panic quarantine, observation without
    cleanup, historical error and stale-handoff disposal.
  - Retention/acknowledgment: configured capacity, saturating `2 * capacity`
    report bound, eviction only for released + holder-acknowledged reports,
    no producer ack/early ack, SE2-H1 settled-watch behavior untouched.
    Neutral tests cover backpressure, ack-gated eviction and early-ack ignore.
  - Shutdown/abandonment: atomic closure before cancellation, checked deadline
    (`checked_add`, `Duration::MAX` tested), `Failed`/`OwnershipLost` stay
    `Outstanding`, only `Reclaimed`/recorded `Abandoned` release, final
    bounded abandonment attempt preserved, abandonment recorded before
    disposal and repeated abandonment unchanged without another attempt.
  - Reclaimer lifetime/fairness: one tracked reclaimer per registry, 750 ms
    attempt budget, 250 ms retry delay, rotating queue, registry core alive
    beyond facade loss, eventual idle exit after settlement, permanent
    retention limitation documented and unchanged. Neutral tests assert
    alternating A/B rotation, budgets, single reclaimer and handle exit.
- Verification (native WSL ext4 `/home/blacketherjojo/src/gev`, existing
  Cargo cache, proxies unset):
  - `--lib`: 424 passed / 0 failed.
  - `se1_shell`: 44 passed; `se2a1_unix`: 17; `se2a1_unix_probes`: 5;
    `se2a1_unix_reclamation`: 5; `se2a2_unix`: 18.
  - `se2a3_unix -- --test-threads=1`: 51 passed / 0 failed (83.29 s).
  - `se2h2_unix -- --test-threads=1`: 7 passed / 0 failed (23.37 s).
  - `cargo test --manifest-path ai/Cargo.toml --all-targets`: 611 passed /
    0 failed / 1 ignored, decomposed: lib 424; `ai_client` 12;
    `ai_host_proof` 5; `ai_real_provider` 2; `ai_session` 16; `ai_stored` 3;
    `c1_downgrade_gate` 1; `se1_collector_memory` 1;
    `se1_collector_perf` 0 passed / 1 ignored; `se1_shell` 44;
    `se2a1_unix` 17; `se2a1_unix_probes` 5; `se2a1_unix_reclamation` 5;
    `se2a2_unix` 18; `se2a3_unix` 51; `se2h2_unix` 7.
  - Neutral custody contract tests (10) also passed on Windows:
    `cargo test --manifest-path ai/Cargo.toml --lib custody::tests --
    --test-threads=1`; `cargo check --manifest-path ai/Cargo.toml
    --all-targets` passed.
  - `git diff --check` clean. Windows `cargo clippy --manifest-path
    ai/Cargo.toml --lib` and `--lib --tests`: no warnings from changed files
    (pre-existing unrelated library/test warnings only). WSL toolchain lacks
    clippy/rustfmt; no whole-repo reformat performed.
- CI (dispatched at exact implementation head SHA
  `67b25cdac22b622c8687ee8434b1c12ab449f85f`; queued/in-progress at recording,
  outcomes unverified here, no prolonged polling):
  - focused `scope=unix-dev`: run
    [50576759523](https://github.com/black-ether/gev/actions/runs/50576759523).
  - `scope=full`: run
    [50576763101](https://github.com/black-ether/gev/actions/runs/50576763101).
- Behavioural difference, limitations and unresolved questions:
  - No intended behaviour change found in the extraction; the previously
    accepted permanent-retention limitation, full Unix cleanup algorithm and
    public contract are unchanged. No previously unknown correctness defect
    requiring a semantic correction was encountered.
  - `DrainReport`/`DrainStop` neutral extraction was allowed to remain
    deferred to SE2b.1; progress mailboxes/collectors remain in Unix code.
  - CI outcomes remain to be verified; independent extraction evaluation and
    merge decision are pending. No Windows code or host enablement included.
- Branch: `feat/se2b0-custody-extraction`
- Baseline branch: `shell-execution`
- Baseline HEAD: `8903080ed10e1bab3fe6e17539b7216bc4008f1d`
- Accepted SE2-H2 implementation: `0568786d5ef64a3a9397304dd0862b65bcc18a19`
- SE2-H2 documentation closeout: `4f7dd64`
- Accepted SE2-H1 implementation: `f5a2736c827957161502f40c22928f2e2291e107`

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

- [x] Verify baseline HEAD and accepted revisions ancestry; create dedicated branch
- [x] Commit 1: platform-neutral types and backend boundary
- [x] Commit 2: registry extraction and Unix adapter
- [x] Commit 3: neutral contract tests and compatibility verification
- [x] Verify all accepted invariants and existing H2 regressions
- [x] Native WSL ext4 final verification suites and lint/diff checks
- [x] Dispatch focused Unix CI and full CI at exact final implementation revision
- [x] Complete/archive task record, push unmerged, report SHAs and preservation table
