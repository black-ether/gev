# SE2-H1 — Shared Custody Contract Hardening

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-20 01:52:55 +0800
- Completed:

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

## Requirements checklist

- [ ] Verify baseline and references
- [ ] Make `CustodyWatch::outstanding()` idempotent after confirmed settlement
- [ ] Restrict custody acknowledgment to barrier-releasing phases; preserve mock/real consistency
- [ ] Add targeted regression tests, including Hana X1 early-acknowledgment probe shape
- [ ] Run affected AI library, SE1 shell and SE2a.3 integration tests (native Linux Cargo cache)
- [ ] Push for focused review, record CI run, record implementation SHA and regression evidence

## Report

_To be filled in._
