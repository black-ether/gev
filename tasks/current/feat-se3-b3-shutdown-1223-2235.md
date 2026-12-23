# SE3-B3 bounded process shutdown

Agent: Codex
Started: 2026-12-23T22:35:16+08:00

## Original prompt

```
Implement SE3-B3. Follow Flowork.

Branch: feat/se3-b-lifecycle
Baseline: aab022cea51926df994739df0b193edef466fe2f

B1 and B2 are complete. 

Use docs/SE3-B-IMPLEMENTATION-PLAN.md as the primary implementation plan.

Initially read:
- Baseline and limits
- B3 — Bounded process shutdown
- Native verification for implementation
- Decisions for review
Read the B2 implementation record and inspect the relevant worker custody, Session retirement and embedded owner interfaces. Consult other plan sections only as needed.

Pay particular attention to:
- Exactly-once executor shutdown and partial initialization failures.
- Shared shutdown deadline and exit-status precedence.
- Unresolved worker ownership even when the native registry is empty.
- Retained failures, pending publication and deposit authorities.
- Bounded diagnostic delivery and preservation of the original answer.
- Deterministic tests for failure paths and shutdown races.
Preserve B1 direct dispatch, incremental observation, B2 retirement semantics and SE3-A admission guarantees.

Proceed directly with implementation. No additional planning document or repository cleanup.

Complete B3 only. Verify affected behavior locally, run the required regression suites, archive, commit and push.

Do not begin D, dispatch CI, merge the branch or enable production shell attachment.

Stop at the B3 completion gate.
```

## Requirements

- [x] Preserve executor shutdown decisions and scoped worker failure evidence
- [ ] Implement bounded process shutdown and deterministic lifecycle tests
- [ ] Verify native shutdown and regression suites at the B3 gate
