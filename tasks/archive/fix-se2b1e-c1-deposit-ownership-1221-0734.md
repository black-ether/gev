# fix-se2b1e-c1-deposit-ownership

- Agent: Pi
- Started: 2026-12-21 07:34 +0800
- Completed: 2026-12-21 07:57 +0800

## Report

- Outcome: done. B1–B3 closed at corrected implementation
  `251fa8a908e6dbb77b8f2b34af5ab4d5a7daeefa` on
  `feat/se2b1e-registered-custody` (unmerged); baseline evaluated
  implementation `7869a2732c964987834383959ddab4226afc23d3`, baseline
  archive `e24e3c0`.
- What changed: added explicit `AwaitingDeposit`/`Depositing` resource
  ownership states with a live deposit-handle count in the shared custody
  boundary; post-fork reservation Drop now preserves a possible late
  owner, in-flight deposit claims are serialized under the map lock
  before backend observation, abandonment/eviction keep the obligation
  charged, unused handles clear empty reservations, and defensive
  terminal publication retains missing-entry owners with diagnostics.
  Documented Windows shutdown as process-terminal, added the ReaderLease
  attach invariant, and fixed the test-only double attach in
  `prepare_stdio`.
- How: added deterministic neutral regressions for B1 (abandon before
  late deposit, capacity-1 admission/shutdown/late disposal, unused
  handle clearing), B2 (ack + report pressure + eviction before late
  deposit), B3 (condvar-paused in-flight deposit raced against
  cancel_no_spawn/pre-fork Drop/post-fork Drop plus admission and
  shutdown, for reclaimed and retained outcomes), and defensive
  missing-entry terminal publication. Claim/rollback/eviction use the
  existing `map -> entry` lock order; no backend hook or wait runs under
  registry locks.
- Verification: Windows 30/30 neutral custody, 120/120 focused Windows
  supervision, 532/532 AI library, 44/44 SE1 shell, `--all-targets`
  check; WSL ext4 444/444 library and integration targets 44/44 SE1,
  17/17 se2a1, 5/5 probes, 5/5 reclamation, 18/18 se2a2, 51/51 se2a3,
  7/7 H1/H2 se2h2; changed-line rustfmt check and `git diff --check`
  clean. Full verification was rerun at the exact corrected revision.
- Left over: Hana's non-blocking observations remain deferred:
  `reclaim_abandon` post-attempt `reaped` residual alignment, shutdown
  terminal-phase deadline snapshot behaviour, unbounded abandon channel,
  and setup identity-loss diagnostic asymmetry. No full CI dispatch.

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

- [x] Add deterministic neutral B1/B2/B3 regressions before production changes
- [x] Explicit deposit ownership obligation state and synchronization
- [x] Defensive terminal publication without panic/forget
- [x] Document Windows shutdown process-terminal contract; ReaderLease attach assertion
- [x] Record deferred non-blocking observations
- [x] Run required verification suites and formatting/diff checks
- [x] Archive results, commit and push unmerged

## Archive detail

### Revisions

- Branch: `feat/se2b1e-registered-custody` (unmerged).
- Baseline evaluated implementation: `7869a2732c964987834383959ddab4226afc23d3`.
- Baseline archive-only commit: `e24e3c0ef19a1eb4ab6688e636a85ba07326fc5a`.
- Corrected implementation: `251fa8a908e6dbb77b8f2b34af5ab4d5a7daeefa` (verified on Windows and WSL).
- Closing commit: archive record only.

### Before/after counterexamples

Before (code at `7869a27`, regressions added first):

- B1 failed with `owner: Disposed, charged: false` after abandonment; a second
  capacity-1 admission was possible and shutdown could report `Drained` while
  the actual lease remained external.
- B2 failed because acknowledged report pressure evicted the uncharged entry;
  the late deposit destination disappeared and could panic/forget the lease.
- B3 failed with `rollback removed an in-flight deposit entry`
  (`Cancel`, `reclaimed=true`): repository observation was outside locks while
  the entry stayed `Running + Active`, so `cancel_no_spawn` removed it.

After (`251fa8a`):

- B1: abandonment keeps `AwaitingDeposit` charged; second admission is
  refused (`capacity`), shutdown returns `Outstanding`, and the late residual
  deposit runs `dispose_abandoned` once before capacity is released. An unused
  handle dropped without depositing conclusively clears the awaiting obligation;
  empty `cancel_no_spawn` rollback with a live unused handle still removes the
  entry.
- B2: eviction under report pressure marks only `report_evicted` while
  `AwaitingDeposit` stays charged; `status_for_dispatch` still recovers the
  original custody id; late deposit disposes once and then removes the evicted
  destination with no panic, orphan, quarantine leak, or terminal retention.
- B3: the condvar gate pauses `finish_unwound` in `observe`; the entry is
  `Depositing`/charged, admission is refused, shutdown is `Outstanding`, and
  `cancel_no_spawn`, pre-fork Drop, and post-fork Drop all leave the entry.
  Reclaimed outcomes release through `release_reclaimed`; retained outcomes
  quarantine the actual lease and dispose once on recorded abandonment.

### Ownership-state transition changes

- Added `ResourceState::AwaitingDeposit` and `ResourceState::Depositing`.
- Added `EntryState::live_deposit_handles`; `CustodyDeposit` registers on
  creation/clone and decrements on Drop.
- Post-fork `CustodyReservation::Drop` only transitions an `Active`, nonterminal
  entry: a live handle sets `Failed + AwaitingDeposit`; no handle sets
  `Failed + Disposed` (existing empty behaviour). Claimed/quarantined states are
  never clobbered.
- `finish_unwound` claims under the map lock before any backend observation,
  setting `Depositing`; missing-entry late deposits are defensively retained in
  `terminal_retained` with operation `late_deposit_unclaimed`.
- `finish_terminal` no longer indexes `map.entries[&id]`: success updates an
  existing entry without panic; failure/panic with a missing entry preserves
  the actual lease and original panic in `terminal_retained`.
- `CustodyDeposit::Drop` clears `AwaitingDeposit` only when the final live
  handle disappears without delivering a lease, and removes a hidden
  `report_evicted` entry after dropping the entry lock.

### Deposit claim and release conditions

- Obligation begins when (a) a post-fork reservation drops unclaimed while at
  least one live deposit handle could still deliver, or (b) `finish_unwound`
  starts with an actual lease and present entry. Creating/cloning a handle
  alone never charges an empty reservation.
- Obligation ends only when: the last live handle drops without delivery;
  `finish_terminal` succeeds after the terminal hook and safe lease drop;
  terminal failure/panic moves the lease to `Retained` (still charged); or
  quarantine publication records the actual lease under the existing barrier
  contract.
- Capacity is released after successful terminal disposal; an unresolved
  retained lease stays charged. Eviction marks `report_evicted` while charged
  and leaves the destination mapped for the late deposit.

### Synchronization and lock order

- Preserved `registry map -> entry state -> quarantine` order. New claim and
  handle-drop paths take map then entry; `RegistryMap::remove` runs only after
  releasing the entry guard.
- Claim under the map lock serializes with `rollback_if_empty` and
  admission/eviction. Backend `observe`/`disarm`/terminal hooks and reclaimer
  attempts run outside registry locks; no blocking wait or backend hook was
  added under a lock.
- `ReaderLease::attach` now asserts a single attachment; `prepare_stdio` skips
  reattaching a reader it just registered in test builds.
- Windows registry shutdown documentation states admission closure is
  process-terminal, not per-session teardown, and hosts must surface retained
  rows via `resources()`.

### Regression results at `251fa8a`

- Windows: neutral custody 30/30; focused Windows suite 120/120; AI library
  532/532; SE1 shell 44/44; `cargo check --all-targets` passed (existing
  se1_shell unused-Result warnings only). Stability test ran normally once in
  the focused suite; no separate five-campaign investigation and no full CI
  dispatch.
- WSL Debian ext4 (detached worktree `/home/blacketherjojo/src/gev-se2b1e`,
  target `/home/blacketherjojo/src/gev/target`): library 444/444; serial
  integrations se1_shell 44/44, se2a1_unix 17/17, se2a1_unix_probes 5/5,
  se2a1_unix_reclamation 5/5, se2a2_unix 18/18, se2a3_unix 51/51,
  se2h2_unix (H1/H2) 7/7. Loopback stub tests need `NO_PROXY` /
  `no_proxy=localhost,127.0.0.1,::1` because the WSL environment exports
  `http_proxy=http://127.0.0.1:9910`; the first run failed with stub HTTP 500
  until excluded, then reran clean.
- Formatting/diff: `git diff --check` passed; all added/changed lines conform
  to `rustfmt --edition 2021` (whole-file rustfmt differences are pre-existing
  baseline formatting in custody.rs, left untouched). No unrelated files.

### Remaining non-blocking observations

Deferred: `reclaim_abandon` post-attempt `reaped` branch ignores
`residual_ownership` / phase alignment; shutdown returns `Outstanding`
immediately for terminal-only charged rows including `Disposing` ignoring the
deadline; unbounded abandon message channel; setup identity-loss auto-cancel
diagnostic asymmetry. Address only the two requested small items directly:
Windows process-terminal shutdown documentation and ReaderLease attach
assertion.

### Context preparation assessment

The evaluation file was not under `gev-docs`; resolved at
`C:\Users\ncode\Downloads\SE2B1E-E1-EVALUATION-HANA.md`. The context packet
was at `gev-docs/context/SE2B1E-CONTEXT-PACKET.md`; its source line numbers are
pinned to `1260817` and were used only for navigation/authoritative contracts
against current source. B1–B3 and applicable accounting/concurrency findings
were read completely. WSL persistent checkout had unrelated dirty edits, so
the existing detached ext4 worktree was used per prior record, and the local
git wrapper plus loopback proxy exclusion were required for verification.
