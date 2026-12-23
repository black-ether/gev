Agent: GPT-6.2 Astra
Started: 2026-12-23 18:45:03 +0800

## Original prompt

Implement SE3-B2. Follow Flowork.

Branch: `feat/se3-b-lifecycle`
Baseline: `e293c0d5d3a9755801b5756b160e18bc83c6b0e9`

B1 is complete. Preserve its direct-dispatch behavior and incremental observation contract.

Use `docs/SE3-B-IMPLEMENTATION-PLAN.md` as the primary implementation plan.

Initially read:
- Baseline and limits
- Incremental observation contract across B
- B2 — Session retirement and worker ownership
- Native verification for implementation
- Decisions for review

Read the B1 implementation record and relevant source. Load other referenced sections only as needed.

Pay particular attention to waiter ownership, termination, failed handoff, direct Drop, idempotent retirement and deterministic lifecycle races.

B1 encountered an unexplained Linux thread-count failure in `reclaimer_thread_exits_after_facade_drop_and_drain`, which passed in isolation and on a full parallel rerun. Account for this observation when verifying B2 thread lifetimes. Do not classify new failures as pre-existing without evidence.

Proceed directly with implementation. No additional planning document.

Complete B2 only. Verify locally, archive, commit and push.

Do not begin B3, dispatch CI, merge the branch or enable production shell attachment.

Stop at the B2 completion gate.

## Requirements

- [ ] Check B1 baseline and preserve direct dispatch and observations.
- [ ] Implement session retirement and worker ownership, including failed handoff and Drop.
- [ ] Prove deterministic races and verify thread lifetimes on required native targets.
- [ ] Archive, commit, push and stop at B2.
