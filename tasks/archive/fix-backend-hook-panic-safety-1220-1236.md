# fix-backend-hook-panic-safety

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 12:36:30 +0800
- Completed: 2026-12-20 12:57:36 +0800

## Report

- Outcome: done (blocking B1 observation/disarming hook panic defect
  reproduced at `67b25cd`, corrected on `feat/se2b0-custody-extraction`,
  locally verified on native WSL ext4 and Windows, pushed unmerged;
  focused and full CI dispatched at the exact corrective revision,
  outcomes unverified here without prolonged polling).
- Baseline reproduction evidence (evaluated implementation `67b25cd`,
  temporary neutral two-resource probe added in the WSL clone and
  reverted after capture; probe tests were not committed):
  - Observation-panic probe (`observe` panics during `settle` of an
    unresolved lease): panic propagated; `phase=Failed`,
    `error="custody settlement interrupted by unwind; lease retained"`,
    `quarantine_len=0`, `drops=1`, `undisarmed_drops=1`. The actual
    unresolved lease was dropped undisarmed during unwinding (destructive
    Unix Drop path), quarantine was empty, and the reservation-drop report
    falsely claimed the lease was retained.
  - Disarming-panic probe (`disarm_drop` panics during transfer after a
    successful residual observation): identical result — panic
    propagated, `phase=Failed`,
    `error="custody settlement interrupted by unwind; lease retained"`,
    `quarantine_len=0`, `drops=1`, `undisarmed_drops=1`.
- Corrective implementation SHA:
  `aa942bac220763c241094c499c28b3982f082285` (current HEAD before
  documentation closeout; includes task record creation).
- What changed:
  - `ai/src/exec/custody.rs`: added an unwind-safe `LeaseOwner` wrapper
    (inner lease is never dropped implicitly; `mem::forget` on unexpected
    owner drop) and `catch_hook` with original panic-payload extraction.
    All backend hooks now borrow the actual lease while the core retains
    continuous ownership across the protected call and recovery path.
    Observation, disarming, attempt, terminal release and terminal
    disposal are caught with the lease outside the closure, so a hook
    panic cannot destroy or lose the lease. Observation/disarming panics
    quarantine the actual lease and publish truthful `Failed` evidence
    (preserving existing cleanup errors, passed live-member facts, unknown
    facts and panic text) without re-invoking the failed hook. Disarming
    is attempted once per handoff; transfer failure and reclaimer-retry
    disarm failure quarantine without repeating it. Explicit abandonment
    whose observation panics records `Abandoned`/`resources_not_reclaimed`
    without re-observing or running a final attempt against an unknown
    identity. Terminal hooks now take `&mut Lease`; on success they must
    leave it safe to drop and the core drops it, while a panic retains the
    actual lease in an internal `terminal_retained` sink with id,
    operation and original panic text, without rewriting terminal
    evidence, reopening a barrier, disposing twice, or dropping the lease.
    Reclaimer exit drain collects quarantine under the lock before running
    protected disarm hooks, so no backend hook executes under a registry
    lock. Documented backend disposition semantics and exact terminal
    guarantees/obligations in the module contract.
  - `ai/src/exec/unix.rs`: `UnixBackend::{release_reclaimed,
    release_ownership_lost, dispose_abandoned}` now borrow `&mut
    OwnedProcess` and call `make_inert()`; the core performs the explicit
    inert drop. Unix cleanup/ownership behaviour is unchanged.
  - Added 10 deterministic neutral regressions in `custody.rs`: settle
    observation panic with known/unknown facts, unwind observation panic,
    settle/unwind/reclaimer-retry disarming panic, abandonment observation
    panic (no repeated observe/extra attempt), terminal disposal panic
    after recorded abandonment (exactly-once disposal, lease retained),
    terminal release panics for proven `Reclaimed` and `OwnershipLost`
    (evidence/barrier unchanged, lease retained), and independent
    process/reader settlement (process cleanup never repeated by a
    reader-only retry; lost process identity with residual reader retained
    without retry/retarget). All assert actual lease identity in
    quarantine/retention, success/drop/undisarmed counters, cleanup
    counts, report evidence and barrier state.
- Backend hook audit and ownership rationale:
  - `settle`: protected `observe` before any state mutation; panic sets
    `settled`, quarantines actual lease, publishes `Failed` with token,
    attempts and known facts preserved. Reclaimed/lost/residual paths use
    protected disarm and terminal helpers. Residual transfer disarms once
    (protected) and hands `LeaseOwner` by value to the reclaimer or
    quarantines on any failure.
  - `finish_unwound`: protected observe/disarm/terminal; observation panic
    or residual disarm panic quarantines the actual lease and publishes
    truthful `Failed` without inventing exit/member facts.
  - `reclaim_abandon`: initial/post-attempt observations protected; no
    repeated failing observe, no extra attempt after observation failure;
    the attempt is counted as before; recorded `Abandoned` precedes
    protected disposal; proven `Reclaimed` evidence is not rewritten by a
    post-attempt observation panic.
  - `transfer` / `quarantine_failed`: disarming occurs once, before
    publication/send; failure returns the same `LeaseOwner`, which is
    inserted into quarantine with no second disarm; H2 handoff/publication
    serialization and stale-publication guards are preserved.
  - `quarantine_lease`/insertion: storage only, no backend hook under the
    quarantine lock; H2 lock order `map -> entry -> quarantine` preserved.
  - Terminal release/disposal (`release_reclaimed`,
    `release_ownership_lost`, `dispose_abandoned`): all calls route
    through `finish_terminal`, protected and outside all locks. Reports
    and barrier states are final before terminal hooks; panics retain the
    actual lease with original panic text and never retry or duplicate.
  - `attempt`: borrowed lease inside `catch_hook`; panic text preserved;
    attempt count unchanged.
  - Private interface revision justified: terminal hooks borrow `&mut
    Lease` instead of consuming by value because consuming by value would
    allow a panicking hook's unwinding to drop the lease inside the hook
    before the core could catch and retain it. The shared public Session
    contract is unchanged.
- Terminal guarantees and remaining backend obligations:
  - Guaranteed by the core: a terminal hook panic cannot reopen a released
    barrier, rewrite terminal evidence, initiate duplicate disposal, or
    destroy/drop the actual lease; the lease is retained internally with
    its panic diagnostic. No automatic abandonment is introduced.
  - Backend obligations: terminal hooks must be unwind-safe with respect
    to the borrowed lease, must not free memory still referenced by
    pending operations, must leave `Lease` safe to drop on success, and
    must remain safe for leases whose destructor was never disarmed or was
    partially disarmed. Catching a panic is not proof of safe resource
    disposal; backend validity proof remains required.
  - Remaining limitation: a terminal-hook panic retains the whole actual
    lease for the process lifetime (intentional safe retention; never
    dropped or retried). Memory/handles associated with a panicked
    terminal hook are not reclaimed automatically. Explicit abandonment
    observation failure deliberately skips the final cleanup attempt to
    avoid targeting an unknown/possibly lost identity.
- Regression results:
  - Targeted neutral custody tests (WSL and Windows): 20 passed / 0
    failed (10 existing + 10 new panic-safety regressions).
  - Native WSL ext4 `/home/blacketherjojo/src/gev` (proxies unset,
    existing Cargo cache):
    - AI library `--lib`: 434 passed / 0 failed.
    - SE1 shell `se1_shell`: 44 passed / 0 failed.
    - SE2a.3 Unix integration `se2a3_unix -- --test-threads=1`: 51
      passed / 0 failed (85.09 s).
    - SE2-H2 watchdog `se2h2_unix -- --test-threads=1`: 7 passed / 0
      failed (24.12 s).
    - AI all-targets `cargo test --all-targets -- --test-threads=1`:
      621 passed / 0 failed / 1 ignored (the release-only perf probe).
  - Windows neutral custody tests: `cargo test --lib custody::tests` 20
    passed / 0 failed; `cargo check --all-targets` passed (only
    pre-existing unrelated test warnings).
  - `git diff --check` clean.
- CI (dispatched at exact implementation SHA
  `aa942bac220763c241094c499c28b3982f082285`; both queued at recording,
  outcomes unverified here):
  - focused `scope=unix-dev`: run
    [50583357972](https://github.com/black-ether/gev/actions/runs/50583357972).
  - full `scope=full`: run
    [50583361372](https://github.com/black-ether/gev/actions/runs/50583361372).
- Left over: CI outcomes pending; independent focused evaluation of B1
  correction pending. No known unresolved correctness issue; no registry
  redesign, Windows implementation, Session redesign, new dependency or
  production host enablement.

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

- [x] Reproduce B1 observation-panic defect at 67b25cd with neutral unresolved lease and disarming-panic probe
- [x] Protect all backend hook call sites with continuous lease ownership and truthful publication
- [x] Audit terminal release/disposal panic guarantees and remaining backend obligations
- [x] Document backend disposition semantics explicitly
- [x] Add deterministic neutral regressions (items 1-7)
- [x] Native WSL ext4 verification suites and Windows checks + AI all-targets
- [x] Dispatch focused Unix CI and full CI at exact corrective implementation SHA; record run IDs
- [x] Complete/archive task record, commit and push unmerged
