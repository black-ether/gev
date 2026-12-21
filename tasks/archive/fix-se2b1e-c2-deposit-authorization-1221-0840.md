# fix: SE2b.1e-C2 Deposit Authorization and Defensive Retention

- Agent: Pi
- Started: 2026-12-21 08:40 +0800
- Completed: 2026-12-21 08:50 +0800

## Report

- Outcome: done. B4/B5 closed at corrected implementation
  `5a28c2df8695579e8cb6ccf0b0ce4be1e42acdb3` on
  `feat/se2b1e-registered-custody` (unmerged); baseline evaluated
  implementation `251fa8a908e6dbb77b8f2b34af5ab4d5a7daeefa`, baseline
  archive head `82d59c8`.
- What changed: made each `CustodyDeposit` capability single-consumption
  (`on_owned_drop(self, ..)`) while retaining cloneable independently
  consumable emergency capabilities; guarded claims to exact entry identity
  and only `Active` (Running/Cleaning) or `AwaitingDeposit`
  (Failed/Abandoned), transitioning to `Depositing` under the map lock.
  Missing-entry deposits resurrect a charged diagnostic `Retained` entry;
  invalid duplicate/repeated claims get a separate charged diagnostic
  `Retained` entry without touching existing quarantine/retained/disposed
  ownership; terminal failure with a missing entry resurrects charged
  retention and terminal success never clears a retained owner. Documented
  the deposit-handle Drop map/entry lock constraint.
- How: added six deterministic regressions before production changes
  covering repeated late deposits after empty rollback at capacity one,
  sequential cloned residual duplicate over quarantine, sequential cloned
  reclaimed duplicate over terminal-retained ownership, concurrent cloned
  duplicate during paused in-flight observation, repeated missing-entry
  deposit, and duplicate after completed transfer. All asserted ownership,
  charge, quarantine/terminal retention, diagnostics, capacity refusal,
  shutdown `Outstanding`, observe/dispose/drop counts and panic evidence.
- Verification: Windows neutral custody 36/36, focused Windows supervision
  120/120, AI library 538/538, SE1 44/44, `--all-targets` check passed; WSL
  ext4 library 450/450 and serial integrations 44/44 SE1, 17/17 se2a1,
  5/5 probes, 5/5 reclamation, 18/18 se2a2, 51/51 se2a3, 7/7 H1/H2
  se2h2 all passed. Changed-line rustfmt check and `git diff --check` clean.
  No separate native stability campaign or full CI dispatch.
- Left over: no blocker. Defensive caller-contract violations can create
  additional charged entries beyond configured capacity (visible, attributed
  and fail-closed), because unauthorized extra actual owners cannot both be
  retained safely and fit a finite bound; valid paths remain bounded by
  reservation capacity and single authorized claim. Previously deferred
  non-blocking findings remain untouched as requested.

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

- [x] Add B4/B5 counterexample regressions before production changes and reproduce failures
- [x] Establish deposit authorization lifecycle and structural single-consumption/enforced claim transitions
- [x] Close B4: visible, attributable, fail-closed retained ownership; no uncharged/entryless retention
- [x] Close B5: state-guarded claims; preserve quarantine/retained owners, charge, panic evidence and exactly-once transfer
- [x] Preserve B1–B3, empty rollback, late deposit, abandonment, eviction, H1/H2, Windows registry, independent settlement, capacity, lock order
- [x] Document deposit-handle Drop lock constraint
- [x] Run required Windows, WSL ext4, H1/H2, all-targets, formatting and diff verification
- [x] Archive exact revisions, lifecycle, capacity/defensive arguments and evidence; commit and push unmerged

## Plan

1. Add deterministic B4/B5 regressions covering repeated late deposits after empty rollback, duplicate residual quarantine, duplicate reclaimed terminal retention, and concurrent cloned duplicate claims; run failing baseline.
2. Make deposit capability single-consumption and enforce state-guarded claim from Active/AwaitingDeposit; retain rejected owners in visible charged entries with diagnostics, without overwriting existing ownership.
3. Update terminal missing-entry retention to resurrect/charge entries; document Drop lock constraint and adapt Windows/Unix call sites.
4. Run full required verification, format changed lines, archive and push unmerged.

## Archive detail

### Revisions

- Branch: `feat/se2b1e-registered-custody` (unmerged, pushed after archive commit).
- Baseline evaluated implementation: `251fa8a908e6dbb77b8f2b34af5ab4d5a7daeefa`.
- Baseline archive head: `82d59c8390135a584a5085776185a049c67087ac`.
- Corrected implementation verified on Windows and WSL:
  `5a28c2df8695579e8cb6ccf0b0ce4be1e42acdb3`.
- Closing commit: archive record only.

### Before/after counterexamples

Before correction (regressions run on `251fa8a`/`82d59c8` source):

- B4: capacity-one registry admitted 5 repeated late deposits after
  `cancel_no_spawn`; failure message:
  `capacity-one registry admitted 5 repeated late deposits; resources=[], terminal_retained=5`.
  `resources()` was empty, shutdown would report `Drained`, and admission
  never refused. Each retained lease was entryless and uncharged.
- B5 residual duplicate: after quarantining residual A, duplicate residual B
  through a cloned capability overwrote A in quarantine; failure:
  `duplicate ownership must be separately charged and visible ... left: 1, right: 2`.
  Only one row existed and A was silently forgotten by `HashMap::insert`.
- B5 successful duplicate over terminal retained owner: after A was retained
  by panicking `release_reclaimed`, duplicate reclaimed B cleared the entry to
  `Disposed`/uncharged; failure:
  `duplicate successful deposit must not release the retained charge ... left: 1, right: 2`.
  Shutdown would report `Drained` while A remained retained.
- B5 concurrent duplicate while first lease was paused in observe: duplicate
  reclaimed B ran terminal release and set the entry `Disposed`/uncharged
  while A was still in flight; failure:
  `duplicate claim must not reset or hide the in-flight owner ... owner: Disposed, charged: false`.
- The additional repeated-missing-entry and post-completed-transfer tests were
  added after the same state machine correction; the defect classes they cover
  were already probe-proven by the original cloned-capability cases above.

After correction (`5a28c2d`):

- B4: first late residual after empty rollback resurrects the original id as a
  charged `Retained { operation: "late_deposit_unclaimed" }` entry with
  diagnostic `entry missing ... actual lease retained`; admission at capacity
  one is refused, shutdown returns `Outstanding` with that id, lease retained
  once, no observe/release/dispose/drop. A cloned capability repeating the
  missing deposit gets a separate charged `duplicate_deposit` entry.
- B5 residual duplicate: quarantine still holds only A; original row remains
  `Quarantined` and charged; B is retained in a separate charged
  `duplicate_deposit` entry with same dispatch/execution and diagnostic
  attribution to original id. A is disposed exactly once on recorded
  abandonment; B remains charged/visible and shutdown stays `Outstanding`.
  Observe count stays 1; no release/dispose/drop for B.
- B5 retained duplicate: original `Retained { release_reclaimed, panicked: true }`
  owner and original panic text remain unchanged; B is a separate charged
  `duplicate_deposit` entry; release hook still called once, B never observed
  or released, no drops, admission refused, shutdown `Outstanding` for both.
- B5 concurrent duplicate: original owner remains `Depositing` and charged
  while paused; B is immediately a separate charged `Failed` retained entry;
  after gate release A publishes quarantine unchanged, B stays retained; only
  A is observed/disposed once and B remains charged/`Outstanding`.
- B5 completed-transfer duplicate: original remains `Disposed`/uncharged after
  A's safe release; B creates a separate charged retained entry and shutdown
  sees B `Outstanding` while A's release hook/drop stays exactly once.
- Defensive terminal publication: missing-entry terminal hook panic resurrects
  a charged `Retained` entry preserving the original panic text and reports
  `entry missing`; late deposit after rollback also resurrects charged entry.

### Deposit authorization lifecycle

- **Reservation**: `reserve()` checks closed/admission/dispatch/capacity under
  the map lock and inserts one `EntryState` with owner `Active`, phase
  `Running`, and a capacity charge. Only genuine no-resource rollback may remove
  it.
- **Unused deposit capability**: `reservation.deposit_handle()` and `clone()`
  register a live capability count but do not change owner or charge. Each
  capability is single-consumption: `on_owned_drop(self, lease)` consumes it,
  and Drop decrements the count after transfer returns. Dropping the final
  capability while owner is `AwaitingDeposit` clears the obligation to
  `Disposed` (and removes an evicted placeholder); an unused capability never
  permanently charges an empty reservation.
- **Authorized resource acquisition**: the only valid lease transfer is the
  consuming `on_owned_drop` call. Under the registry map lock, claim requires
  exact `(id, EntryShared)` identity and one of: owner `Active` with phase
  `Running`/`Cleaning`, or owner `AwaitingDeposit` with phase
  `Failed`/`Abandoned`. It transitions owner to `Depositing` before any
  backend hook. Rollback requires `Running + Active` under the same map lock,
  so rollback and valid claim are serialized; the destination cannot be
  removed by a legitimate transfer.
- **Outstanding ownership obligation**: any charged owner/phase remains visible
  in `resources()` and counted by admission. Post-fork reservation Drop keeps
  `AwaitingDeposit` only when live capabilities remain; recorded abandonment
  releases the barrier but not the owner charge; quarantine/reclaimer/retained
  owners stay charged until safe terminal release.
- **In-flight transfer**: owner `Depositing`; the lease is held in
  `LeaseOwner`; observation, disarm, quarantine transfer, terminal release and
  reclaimer transfer are protected and exactly-once; duplicate claims see
  `Depositing` and are rejected.
- **Completed transfer**: on successful terminal hook and safe lease drop, the
  map lock updates the exact still-present entry from non-`Retained` owner to
  `Disposed`, then removes it only if report-evicted. A retained owner is never
  cleared by a later success. Quarantined/residual/reclaimer transfers remain
  charged until their own terminal path.
- **Confirmed empty rollback**: `cancel_no_spawn` and pre-fork Drop remove only
  `Running + Active`. A live unused capability does not prevent removal. If a
  resource-bearing transfer later arrives for that removed destination, it is
  a caller-contract violation handled by missing-entry charged resurrection,
  not by treating rollback as successful custody.
- **Invalid or repeated transfer**: rejection covers missing destination,
  entry mismatch, `Depositing` duplicate (sequential or concurrent), and any
  owner other than valid `Active`/`AwaitingDeposit` (including `Quarantined`,
  `Retained`, `Disposed`, `Reclaimer`, `Disposing`, `UnknownAcquisition`).
  Existing state/quarantine/retention is never mutated. The incoming lease is
  disarmed under protection (panic appended to diagnostic), retained as a
  charged diagnostic entry, never observed/released/disposed automatically.

The old `Clone + &self` interface allowed one capability to transfer repeatedly
and cloned capabilities to race; consuming `self` removes same-capability
repeat structurally, while `Clone` remains for legitimate independent emergency
links and state-guarded claim rejects cloned/parallel duplicates. No new
defensive collection was added: missing entries reuse their original entry id,
and invalid duplicates receive unique charged entries using the existing
`CustodyId` allocator and terminal retention sink.

### Capacity enforcement argument

- Valid path by construction: reservation is the only admission gate, atomic
  under the map lock with capacity counting of charged entries; one reservation
  yields one entry and one dispatch-identity mapping. A valid claim transitions
  that same entry once to `Depositing` before resource-bearing observation and
  is serialized against rollback. Every terminal success drops the actual lease
  before releasing its one charge, and terminal failure/retention keeps the
  charge. Reader emergency links and other cloned capabilities share the same
  entry state, so at most one claim can become authorized; all others are
  invalid. Thus a valid execution consumes at most one charge and unused
  capabilities consume none.
- Defensive/caller-contract path: unauthorized extra actual leases are retained
  with retroactively charged, visible entries. This makes admission refuse and
  shutdown report `Outstanding`/fail closed, but it does **not** retroactively
  establish the original hard capacity bound: the unauthorized resources
  already exist beyond the one reserved slot and the retained set can exceed
  capacity by the number of caller-violating transfers. A finite storage bound
  cannot coexist with never dropping, forgetting, or auto-abandoning arbitrary
  extra actual owners; the design prioritizes visibility, attribution and
  fail-closed admission/shutdown over hiding or unsafely destroying them.

### Defensive-path limitations and non-recreation of B4/B5

- Every `terminal_retained` item is now paired one-to-one with a charged entry
  (`debug_assert` unique id per retention): missing-entry transfer resurrects
  its original entry; duplicate invalid transfer creates a synthetic charged
  entry; normal terminal failure updates its existing live charged entry. No
  production path pushes an entryless retention. The sink can still grow only
  with distinct unauthorized retained leases, which are all charged and
  visible; success with a missing entry has no remaining owner (lease safely
  dropped) and creates no retention.
- B4 cannot recur through rollback/eviction/terminal transitions: valid claims
  take the map lock before observation and serialize rollback; eviction marks
  only `report_evicted` while charged and never removes a charged destination;
  missing destination in a deposit or terminal failure routes through
  `retain_unexpected_owner` and resurrects/charges an entry; synthetic duplicates
  are charged; `CustodyDeposit::Drop` only clears `AwaitingDeposit` after all
  live capabilities are gone and removes only an evicted uncharged placeholder.
- B5 cannot recur through another transition: no valid claim is possible
  outside `Active(Running/Cleaning)` or `AwaitingDeposit(Failed/Abandoned)`;
  `Depositing` is exclusive under the map lock; rejected claims never enter
  observe/quarantine/terminal hooks and never mutate existing owner/quarantine;
  terminal success explicitly refuses to clear a `Retained` owner; duplicate
  residual/retained/concurrent/completed/missing cases each retain with a
  distinct charged entry. Existing B1–B3 abandonment/rollback/quarantine
  synchronization and original panic payload preservation are unchanged.

### Synchronization and Drop lock constraint

- Preserved lock order `registry map -> entry state -> quarantine`; terminal
  retention is a leaf lock taken under map/entry in the new helper paths.
  `claim_in_flight_deposit` and rollback both hold map then entry; eviction and
  admission hold map. `retain_unexpected_owner` holds map while checking/creating
  the target entry and pushing its retention; no backend hook, wait, I/O, or
  hook panic runs under any registry lock. Disarm occurs outside locks before
  defensive retention; observe/release/dispose/reclaimer hooks remain outside
  locks. Synthetic dispatch lookup never overwrites an existing mapping.
- `CustodyDeposit::Drop` takes map then entry, decrements the capability count,
  releases the entry guard before `map.remove`, and may remove only an evicted
  cleared placeholder. Its doc comment states the new implicit constraint:
  never drop a deposit handle while the same thread holds the registry map or
  entry lock. Consuming `on_owned_drop` drops its authority only after
  `finish_unwound` returns with all locks released; Unix and Windows call sites
  drop handles outside locks (Windows `AcquisitionGuard`/`PublishedProcess`
  now hold the authority in an `Option` and transfer it once; reader emergency
  links remain intact).

### Verification evidence at `5a28c2d`

- Windows: neutral custody 36/36; focused Windows supervision 120/120
  (including the stability test once); AI library 538/538; SE1 shell 44/44;
  `cargo check --all-targets` passed (existing se1_shell warnings only).
- WSL Debian ext4 (detached worktree `/home/blacketherjojo/src/gev-se2b1e`,
  target `/home/blacketherjojo/src/gev/target`, `NO_PROXY`/`no_proxy` set for
  loopback stubs): library 450/450; serial integrations se1_shell 44/44,
  se2a1_unix 17/17, se2a1_unix_probes 5/5, se2a1_unix_reclamation 5/5,
  se2a2_unix 18/18, se2a3_unix 51/51, se2h2_unix H1/H2 7/7.
- Formatting/diff: all changed/new lines conform to `rustfmt --edition 2021`
  (zero overlapping new-line diffs; pre-existing whole-file formatting
  differences left untouched); `git diff --check` clean. No separate native
  stability campaign or full CI dispatch.
