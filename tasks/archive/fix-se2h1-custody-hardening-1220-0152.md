# SE2-H1 — Shared Custody Contract Hardening

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-20 01:52:55 +0800
- Completed: 2026-12-20 02:05:43 +0800

## Report

- Outcome: done (targeted hardening implemented, locally verified, committed
  and pushed unmerged for focused review; Hana independently accepted both
  hardening items; documentation closeout complete).
- Implementation SHA: `f5a2736c827957161502f40c22928f2e2291e107`.
- What changed:
  - Added an explicit `CustodyState.settled` marker and settlement clearing:
    once `CustodyWatch::outstanding()` observes a barrier-releasing report
    (or recorded unconfirmed abandonment/clean completion), repeated
    observation returns false, clears the pinned executor, does not fall
    back to `cleanup_failed`, and `custody_report()`/`abandon_custody()` no
    longer synthesize an unconfirmed `CustodyId(0)` record.
  - Restricted `CustodyRegistry::acknowledge()` to barrier-releasing phases
    (`Reclaimed`/`Abandoned`); early acknowledgment while running/cleaning/
    unresolved/failed/ownership-lost is ignored and cannot make a future
    terminal report evictable. Mirrored the same phase restriction in
    `MockExecutor::acknowledge_custody` with observable
    `custody_acknowledged()` tracking.
  - Added regressions:
    `exec::tests::custody_watch_outstanding_is_idempotent_after_confirmed_settlement`,
    `exec::mock::tests::acknowledgment_is_restricted_to_barrier_releasing_phases`,
    and converted X1 shape
    `se2a3_unix::early_ack_while_unresolved_does_not_make_abandoned_report_evictable`.
- How: `CustodyState` in `ai/src/exec/mod.rs` now records confirmed
  settlement independently of `cleanup_failed`, stores it under the held
  custody lock at settlement, and consults it in `outstanding()`,
  `custody_report()`, and `abandon_unconfirmed()`. `ai/src/exec/unix.rs`
  gates `holder_observed` on `phase.releases_barrier()`. `ai/src/exec/mock.rs`
  tracks holder acknowledgment with the same gate.
- Verification:
  - Baseline/references verified: branch `shell-execution` at `1c41062`,
    accepted `dd5aab5` is an ancestor, Hana C2 evaluation and archived C2
    task record present.
  - Targeted regressions: 3 passed / 0 failed (new watch idempotence unit
    test, mock phase-gate unit test, converted X1 integration test).
  - Native WSL ext4 checkout `/home/blacketherjojo/src/gev`, existing Linux
    Cargo cache, proxies unset:
    - `--lib`: 414 passed / 0 failed
    - `--test se1_shell`: 44 passed / 0 failed
    - `--test se2a3_unix -- --test-threads=1`: 51 passed / 0 failed
    - Total affected suites: 509 passed / 0 failed.
  - `git diff --check` clean.
- Independent acceptance (Hana):
  - Settlement idempotence verified.
  - No premature barrier release.
  - Early acknowledgment cannot enable terminal report eviction.
  - Mock and real acknowledgment semantics agree.
  - Three targeted regressions independently passed.
  - X1 independently reproduced the defect at baseline `1c41062` and passed
    at the candidate.
- CI: focused `scope=unix-dev` run
  [50520429558](https://github.com/black-ether/gev/actions/runs/50520429558)
  verified at exact implementation SHA
  `f5a2736c827957161502f40c22928f2e2291e107`, success, Unix 3/3.
- Left over: none for SE2-H1. No custody redesign, host-policy change,
  accepted-limitation reopening, or Windows implementation begun.

## Original prompt

Implement the two non-blocking hardening items identified in Hana's accepted SE2a.3-C2 evaluation before Windows implementation begins.

### Baseline

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `shell-execution`
- Consolidated HEAD: `1c41062`
- Accepted Unix implementation: `dd5aab55980e8ccf40fdef7758b8cac3635785f2`

References:

- `C:\Users\ncode\Downloads\SE2A3-C2-E1-EVALUATION-HANA\SE2A3-C2-E1-EVALUATION-HANA.md` — section 6, items 1–2.
- `tasks/archive/fix-se2a3-c2-corrections-1220-0043.md`

Verify reference locations and baseline.

### Changes

1. Make `CustodyWatch::outstanding()` idempotent after confirmed settlement. Repeated observation must not resurrect a barrier or fabricate an unconfirmed abandonment record.

2. Restrict custody acknowledgment to barrier-releasing phases. Premature acknowledgment must not make a future terminal report eligible for eviction. Preserve mock/real contract consistency.

### Verification

Add targeted regressions for both defects, including Hana's X1 early-acknowledgment probe shape.

Run the affected AI library, SE1 shell and SE2a.3 integration tests. Reuse the native Linux Cargo cache.

Do not redesign custody, change host policy, reopen accepted limitations or begin Windows implementation.

Record implementation SHA, regression evidence and task record. Push for focused review and record the relevant CI run without prolonged polling.

## Closeout follow-up prompt (verbatim)

Complete the SE2-H1 documentation closeout on the consolidated `shell-execution` branch.

Accepted implementation: `f5a2736c827957161502f40c22928f2e2291e107`.

Task record: `tasks/current/fix-se2h1-custody-hardening-1220-0152.md`.

Hana independently accepted both hardening items:

- Settlement idempotence verified.
- No premature barrier release.
- Early acknowledgment cannot enable terminal report eviction.
- Mock and real acknowledgment semantics agree.
- Three targeted regressions independently passed.
- X1 independently reproduced the defect at baseline `1c41062` and passed at the candidate.
- CI run 50520429558 verified at exact implementation SHA, success, Unix 3/3.

Complete the checklist and Report, record independent acceptance, and archive the task record.

Documentation only. No production changes, additional testing or Windows implementation. Commit and push.

## Requirements checklist

- [x] Verify baseline and references
- [x] Make `CustodyWatch::outstanding()` idempotent after confirmed settlement
- [x] Restrict custody acknowledgment to barrier-releasing phases; preserve mock/real consistency
- [x] Add targeted regression tests, including Hana X1 early-acknowledgment probe shape
- [x] Run affected AI library, SE1 shell and SE2a.3 integration tests (native Linux Cargo cache)
- [x] Push for focused review, record CI run, record implementation SHA and regression evidence
- [x] Documentation closeout: independent acceptance recorded and task record archived
