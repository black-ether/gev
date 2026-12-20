# fix-se2h2-abandonment-concurrency

- Agent: DeepSeek-V4.1-Flash-1214 (pi)
- Started: 2026-12-20 10:29:41 +0800
- Completed: 2026-12-20 10:45:38 +0800

## Report

- Outcome: done (both defects reproduced at baseline, corrected,
  locally verified, committed and pushed unmerged on
  `fix/se2h2-abandonment-concurrency`; focused CI dispatched and
  outcome not polled).
- Baseline reproduction evidence:
  - Probe branch `probe/se2h2-baseline` (commits `7f47b84`, `1e7cf86`)
    was based on `030ce2173953841fdae5fbd9b7ecf3d892436b4d` and added
    only the inert handoff-seam instrumentation plus the new probe
    tests (no defect corrections).
  - Against that baseline, all three H2.1 watchdog helpers were killed
    at their bounds (`h21_repeated_reclaimed` 12 s,
    `h21_repeated_abandoned` 12 s, `h21_racing_reclamation` 25 s),
    demonstrating recursive entry-lock deadlock in released phases.
  - The deterministic H2.2 handoff probe completed abandonment during
    the seam, then observed the stale publication overwrite it: final
    report was `Failed` with
    `last_error = "custody transfer to the registry reclaimer failed"`
    instead of `Abandoned`.
  - The concurrent direct-abandon/ack/eviction probe also hit the
    baseline recursive released-phase lock and was killed by its 20 s
    watchdog.
- Implementation SHA:
  `0568786d5ef64a3a9397304dd0862b65bcc18a19` (production fix in
  `b474682`; follow-ups `306a2c3`, `10af05f`, `0568786` add coverage
  and CI wiring).
- What changed:
  - H2.1: `CustodyRegistry::abandon` snapshots an already
    barrier-releasing report under the existing entry guard via
    `EntryShared::report_locked` instead of recursively calling
    `report`; no mutation, cleanup attempt or evidence change occurs
    on repeated abandonment.
  - H2.2: quarantine ownership transfer and terminal publication are
    serialized through entry state with documented lock order
    `registry map -> entry state -> quarantine`
    (`RegistryInner::quarantine_lease`/`take_quarantine`).
    `quarantine_failed` inserts the inert lease, then publishes
    `Failed` only if the entry is still not barrier-releasing; if
    abandonment already removed the lease and recorded `Abandoned`, it
    skips publication and removes only any leftover lease. Direct and
    reclaimer abandonment remove quarantined leases under the entry
    lock, record `Abandoned` before dropping the inert lease outside
    all locks, and cannot overwrite or resurrect terminal reports
    (including after holder acknowledgment/eviction). The reclaimer
    handles quarantined leases and terminal `Failed`/`OwnershipLost`
    entries under the same entry lock; `finish_unwound` and reclaimer
    quarantine paths dispose of leftover leases only after checking
    barrier-releasing state and releasing locks.
  - Added deterministic test seam
    `test_seams::{arm_quarantine_before_publish,
    release_quarantine_before_publish, QUARANTINE_BEFORE_PUBLISH_ENTERED}`
    at the handoff point, outside all registry locks and inert in
    production.
  - Added `ai/tests/se2h2_unix.rs`: watchdog-bounded subprocess probes
    for repeated `Reclaimed`/`Abandoned` abandonment and racing
    reclamation; deterministic handoff overwrite, eviction-during-
    handoff, and concurrent direct-abandon/ack/eviction regressions.
  - Added the SE2-H2 test step to the `unix-dev` CI lane.
- How: In `ai/src/exec/unix.rs`, released abandonment now returns a
  snapshot taken under the held entry lock; abandoned/terminal
  transitions take quarantine ownership under the same entry lock and
  dispose of inert leases only after both locks are released; stale
  `Failed` publication is guarded by the barrier-releasing phase check.
  All verification ran in the native WSL ext4 checkout
  `/home/blacketherjojo/src/gev` with native Cargo cache and proxies
  unset.
- Verification:
  - Targeted regressions at final revision `0568786`:
    `se2h2_unix` 7 passed / 0 failed.
  - AI library `--lib`: 414 passed / 0 failed.
  - SE1 shell `--test se1_shell`: 44 passed / 0 failed.
  - SE2a.3 Unix integration `--test se2a3_unix -- --test-threads=1`:
    51 passed / 0 failed.
  - `git diff --check` clean.
- CI: focused `scope=unix-dev` run
  [50572006850](https://github.com/black-ether/gev/actions/runs/50572006850)
  dispatched at exact implementation SHA
  `0568786d5ef64a3a9397304dd0862b65bcc18a19`; queued at dispatch,
  outcome unverified here (polling stopped).
- Left over: focused CI outcome pending; independent focused
  evaluation. No known unresolved correctness issue, no registry
  extraction, no Windows implementation, no host enablement, no new
  dependencies.

## Original prompt

# SE2-H2 — Abandonment Concurrency Corrections

## Objective

Correct the two existing custody registry defects identified during Codex's independent Windows architecture review.

This is a targeted prerequisite to SE2b.0, not a reopening of the accepted Unix architecture.

## Repository and baseline

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `shell-execution`
- Baseline: `030ce2173953841fdae5fbd9b7ecf3d892436b4d`
- Accepted Unix implementation: `dd5aab55980e8ccf40fdef7758b8cac3635785f2`
- Accepted shared hardening: `f5a2736c827957161502f40c22928f2e2291e107`

Create a dedicated corrective branch from the verified baseline.

## References

- `C:\Users\ncode\scripts\gev\docs\SE2B1-DESIGN-EVALUATION-CODEX.md` — section 5, Existing hazards to isolate before extraction. Supplied with this assignment; verify local location.
- `C:\Users\ncode\Downloads\SE2A3-C2-E1-EVALUATION-HANA\SE2A3-C2-E1-EVALUATION-HANA.md`
- `tasks/archive/fix-se2a3-c2-corrections-1220-0043.md`
- `tasks/archive/fix-se2h1-custody-hardening-1220-0152.md`

## H2.1 — Recursive entry lock

Codex identified that `abandon` in `ai/src/exec/unix.rs`, approximately lines 1458–1464, calls `shared.report(id)` while still holding the entry mutex.

`report`, approximately line 1116, acquires the same non-reentrant mutex.

Reproduce the defect before correcting it.

Required invariants:

- Repeated abandonment of Reclaimed or Abandoned custody returns the existing report without deadlocking.
- Abandonment racing successful reclamation cannot recursively acquire the entry lock.
- No additional cleanup attempt is initiated for already released custody.
- Existing terminal evidence remains unchanged.

Use watchdog-bounded subprocess tests so the original defect cannot hang the entire test suite.

## H2.2 — Terminal overwrite race

Codex identified that `quarantine_failed`, approximately lines 1753–1771, inserts a returned lease into quarantine and subsequently publishes Failed.

An already queued abandonment request can remove that lease and publish Abandoned between these operations.

The stale Failed publication can then overwrite the released report.

Reproduce the ordering with deterministic synchronization seams.

Required invariants:

- Quarantine ownership transfer and report publication cannot race into contradictory states.
- Stale publication cannot overwrite a barrier-releasing terminal report.
- Exactly one accountable owner retains or disposes of the lease.
- Abandonment is recorded before disposal.
- Holder acknowledgment and eviction remain consistent with SE2-H1.
- No cleanup, blocking I/O or external callback under registry locks.

Cover concurrent direct abandonment, acknowledgment and eviction.

## Verification

1. Demonstrate the original defects against the baseline using bounded deterministic probes.
2. Convert probes into regression tests with corrected assertions.
3. Run targeted regressions first.
4. Run the AI library, SE1 shell and SE2a.3 Unix integration suites using the existing native WSL ext4 Cargo cache.
5. Dispatch focused Unix CI at the exact implementation revision. Record the run without prolonged polling.

## Scope restrictions

- No generic registry extraction.
- No Windows implementation.
- No shared contract redesign.
- No production host enablement.
- No unrelated cleanup or refactoring.
- No new dependencies.

Complete and archive the task record, commit and push unmerged for independent focused evaluation.

Report baseline reproduction evidence, implementation SHA, test results, CI run and any unresolved issue.

The subsequent SE2b.0 extraction must start from the independently accepted corrected baseline.

## Requirements checklist

- [x] Create dedicated corrective branch from verified baseline `030ce217...`
- [x] H2.1 reproduce recursive entry-lock deadlock against baseline with bounded probe
- [x] H2.1 regression tests with watchdog-bounded subprocesses; repeated abandonment of Reclaimed/Abandoned returns report, no recursive lock during reclamation race, no extra cleanup for released custody, terminal evidence unchanged
- [x] H2.2 reproduce terminal overwrite ordering against baseline with deterministic synchronization seams
- [x] H2.2 regression tests: quarantine transfer/publication cannot race to contradictory states; stale publication cannot overwrite barrier-releasing terminal report; one accountable owner; abandonment recorded before disposal; holder ack/eviction consistent with SE2-H1; no cleanup/blocking I/O/external callback under registry locks
- [x] H2.2 cover concurrent direct abandonment, acknowledgment and eviction
- [x] Run targeted regressions, AI library, SE1 shell, SE2a.3 Unix integration suites in native WSL ext4 cache
- [x] Dispatch focused Unix CI at exact implementation revision and record run
- [x] Complete and archive task record; commit and push unmerged (report baseline reproduction evidence, implementation SHA, test results, CI run, unresolved issues)
