# fix-windows-resource-ownership — task record

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-20T17:29:48+08:00 (2026-12-20T09:29:48Z)
- Completed: pending

## Original prompt

# SE2b.1b-C1 — Windows Resource Ownership and Panic Safety

## Objective

Correct B1, B2, B3 and B6 from Codex's SE2b.1b-E1 evaluation.

Preserve the independently verified Windows launch, containment, assignment, resume and normal process supervision behaviour.

B4 and B5 will receive a separate corrective assignment. Do not expand this round into settlement-evidence redesign.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1b-windows-process-supervision`
- Baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`
- Evaluated implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`
- Documentation closeout: `79e4c55`

Continue on the existing branch.

## Required references

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/feat-se2b1b-windows-process-supervision-1220-1636.md`
- `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`
- SE2b.1b-E1 evaluation report:
C:\Users\ncode\scripts\gev\tasks\archive\SE2B1B-E1-EVALUATION-CODEX.md

Independent evaluation artifacts:

- `tasks/archive/SE2B1B-E1-probes/run.py`
- `tasks/archive/SE2B1B-E1-probes/checks.rs`
- `tasks/archive/SE2B1B-E1-probes/fixture.rs`
- `tasks/archive/SE2B1B-E1-probes/results.txt`

Verify availability of these artifacts. If absent, record the limitation and reproduce the relevant findings independently.

## A. Reproduce the blockers

Use Codex's probes where available.

Relevant probe names:

- B1: early
- B2: panic_unresolved, double_panic, published_panic
- B3: close_error, terminal_panic
- B6: default parallel Windows test execution

Record baseline evidence before modifying the implementation.

The evaluation runner supports:

```powershell
python tasks/archive/SE2B1B-E1-probes/run.py 5dcec3b2755f68b5213d1aacbe39a4e30086f7ec --parallel
```

Use bounded watchdogs for panic and native process tests.

## B. B6 — Isolate test fixtures first

Correct interference between process-wide fault switches, counters, barriers and capture slots.

Either isolate fault state per test execution, including associated supervisor and reclaimer threads, or internally serialize all interacting fixtures.

Requirements:

- Unrelated tests cannot consume another test's fault.
- No cross-test capture or membership observations.
- No reliance on external --test-threads=1 for correctness.
- Preserve meaningful concurrency inside individual tests.
- Ensure reclaimer activity cannot contaminate subsequent fixtures.

Do not modify CI to conceal the issue.

## C. B1 — Accountable prelaunch setup ownership

Establish ownership of supplied standard handles from execute_process entry.

Cover all early exits and unwind paths, including:

- Already cancelled.
- Zero timeout.
- Deadline overflow.
- Invalid application path.
- Invalid working directory.
- Malformed command line.
- Malformed environment.
- Registry admission refusal.
- Job creation or configuration failure.
- Attribute-list setup failure.
- Panic before arming.
- Native creation failure.

Transfer setup ownership exactly once into the armed acquisition lease.

Ordinary disposable resources may use a narrowly scoped disposal guard where safe. Do not introduce destructive Drop for unresolved process or Job Object ownership.

No Complete cleanup result while owned setup resources remain unaccounted for.

Verify actual handle closure, broken-pipe evidence where applicable and exact disposal accounting.

## D. B2 — Remove active supervision from destructors

AcquisitionGuard Drop must not initiate process termination, waiting, Job Object queries or emergency supervision.

Keep the actual resource owner outside protected emergency cleanup.

Requirements:

- Protect normal and emergency cleanup against unwinding.
- Preserve the original panic payload.
- A secondary cleanup panic must not abort the host.
- Deposit actual residual ownership if cleanup cannot finish.
- Preserve dispatch identity and truthful outstanding custody.
- Do not automatically abandon.
- Do not introduce hidden cleanup retries.

A destructor may perform the existing accountable deposit or safely dispose proven-idle setup. It must not start active process supervision.

Verify both confirmed-acquisition and post-publication panic paths.

## E. B3 — Preserve ownership across disposal failure

Correct all affected handle disposal paths.

Do not remove the last accountable owner before close succeeds or identity loss is established.

Distinguish:

- Confirmed successful close.
- Rejected close with identity still established.
- Genuine identity loss.
- Ambiguous or interrupted disposal.

Requirements:

- A close failure must not silently erase a live resource.
- Panic before native close must preserve the actual handle.
- Do not blindly retry a potentially stale handle number.
- Preserve residual ownership through borrowed terminal hooks.
- Do not claim Complete or Reclaimed while required disposal remains unproved.
- Recorded abandonment must remain distinct from successful reclamation.
- Preserve established process settlement evidence independently of disposal.
- Disposal recovery must not repeat positively settled termination operations.

Respect the accepted SE2b.0 terminal-hook panic-safety contract.

Do not redesign shared custody. If a narrowly necessary shared change is discovered, document its justification and run affected Unix regressions.

## F. Regression tests

Add focused regressions covering:

1. All reproduced prelaunch handle leaks.
2. Setup acquisition failures and pre-arming unwind.
3. Exact ownership transfer into the armed lease.
4. Confirmed-acquisition panic with unresolved cleanup.
5. Secondary emergency-cleanup panic under an isolated watchdog.
6. Original panic preservation after publication.
7. Native protected-handle close failure.
8. Panic immediately before native close.
9. Actual residual ownership retained in the lease.
10. Recorded abandonment without false reclamation.
11. No repeated termination after positive process proof.
12. Parallel fixture isolation.

Use actual native handles and deterministic fault seams.

Distinguish injected failure conditions from ordinary production behaviour.

## G. Verification

Run on native Windows:

- All Windows process and ownership tests under default parallel execution, three consecutive runs.
- The same focused suite serially.
- Neutral custody tests.
- AI library tests under default execution.
- SE1 shell regressions.
- AI all-targets compilation check.
- git diff --check.

Rerun relevant independent Codex probes against the corrective revision where available.

If shared custody changes, run affected Unix regressions using native WSL ext4.

No full CI dispatch is required for a Windows-private correction.

## Deliverables

Use separate checkpoint commits for:

1. Test isolation.
2. Prelaunch setup ownership.
3. Panic-safe cleanup boundaries.
4. Disposal ownership and regressions.

Archive the corrective task record with:

- Exact baseline and implementation SHAs.
- B1/B2/B3/B6 reproduction and closure evidence.
- Resource ownership and disposal rationale.
- Native parallel and serial verification.
- Independent probe results.
- Remaining B4/B5 obligations.
- Exact archive path.

Commit and push unmerged for focused independent evaluation.

## Scope restrictions

- No B4/B5 redesign beyond changes strictly required by ownership corrections.
- No named pipes or overlapped reader.
- No combined supervision.
- No shell transport.
- No Session changes.
- No host enablement.
- No new dependencies.
- No unrelated refactoring.

Stop after B1, B2, B3 and B6 are corrected and verified.

## Requirements checklist

- [ ] Verify required references and independent artifacts availability.
- [ ] Reproduce B1/B2/B3/B6 baseline evidence before implementation changes.
- [ ] B6: isolate/serialize interacting Windows test fixtures; verify parallel isolation.
- [ ] B1: accountable prelaunch setup ownership for all exits/unwinds; exact transfer to armed lease.
- [ ] B2: remove active supervision from destructors; panic-safe cleanup preserving payload/custody.
- [ ] B3: preserve ownership across disposal failure with distinct close/identity/ambiguous outcomes.
- [ ] Add focused regressions 1–12 with native handles and deterministic fault seams.
- [ ] Native Windows verification: parallel x3, serial, custody, AI lib, SE1 shell, all-targets, diff check.
- [ ] Rerun independent Codex probes against corrective revision.
- [ ] If shared custody changed, run affected Unix regressions on native WSL ext4.
- [ ] Checkpoint commits (isolation, prelaunch ownership, panic-safe cleanup, disposal/regressions), archive task record, commit/push unmerged.

## Log

- 2026-12-20T17:29:48+08:00: Created task record before repository inspection.
- 2026-12-20T17:31Z (clock ~17:31+08): Verified all required references/artifacts present; reproduced baseline with Codex probes at `5dcec3b` (`early` leaks ×8, `double_panic` exit `3221226505`, `terminal_panic` handle absent from lease, `close_error` protected handles open after Reclaimed, parallel Windows suite failed 16/33) and saved output.
- 2026-12-20T17:36+08:00: Implemented B6 fixture serialization with process-wide seam reset and Windows reclaimer lifecycle wait; added focused fixture serialization regression; windows suite 34/34 under default parallel execution.
- 2026-12-20T17:50+08:00: Implemented B1 scope: `PrelaunchSetup` owns supplied standard handles from `execute_process` entry, transfers job/stdio once into the armed lease, disposes on all early exits/setup failures/unwind, and reports non-Complete cleanup on disposal failure; added early-exit, setup-failure, pre-arming panic and single-transfer regressions; windows suite 37/37 default parallel.
- 2026-12-20T18:00+08:00: Implemented B2 scope: removed active cleanup from `AcquisitionGuard` Drop (deposit-only for confirmed residual); protected confirmed-acquisition and emergency cleanup with original panic preservation and residual deposit; added unresolved confirmed panic, original-payload post-publication panic, and isolated double-panic watchdog regressions; windows suite 41/41 default parallel.
- 2026-12-20T18:25+08:00: Implemented B3 scope: explicit close outcomes (closed, rejected with identity retained, identity lost, ambiguous, interrupted/no blind retry); in-place lease disposal retaining actual handles; settlement proof cached independently from disposal so recovery never repeats termination; terminal hooks retain residual lease through core panic retention; setup failure/custody accounting; added protected stdio/job, pre-close panic, lease retention/recovery, abandonment-distinct-from-reclamation, and no-repeated-termination regressions; windows suite 48/48 default parallel.

## Report

Outcome: in progress — B6/B1/B2/B3 checkpoint implementations done; final verification/probes/archive pending.
