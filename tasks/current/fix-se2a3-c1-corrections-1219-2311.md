# SE2a.3-C1 — Consolidated Corrective Implementation

- Agent: Ether
- Started: 2026-12-19 23:11 +0800
- Completed: (pending)
- Branch: `se2a3-unix-integration-custody`
- Accepted baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`
- Rejected candidate: `84d8dcff02b706b070f8b2a517dcc806d505f87b`
- Evaluation: `SE2A3-E1-EVALUATION-Pi.md` (B1–B13 + obligation closure table)

## Original prompt (verbatim)

# SE2a.3-C1 — Consolidated Corrective Implementation

Implement the corrections identified in your SE2A3-E1 independent evaluation.

You are now acting as the implementer, not the acceptance evaluator.

## References

Repository: `C:\Users\ncode\scripts\gev`

Branch: `se2a3-unix-integration-custody`

Rejected candidate: `84d8dcff02b706b070f8b2a517dcc806d505f87b`

Accepted baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`

Authoritative documents:

- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md`
- `C:\Users\ncode\Downloads\SE2A3-E1-EVALUATION-Pi\SE2A3-E1-EVALUATION-Pi.md`
- `C:\Users\ncode\Downloads\SE2A3-E1-EVALUATION-Pi\SE2A3-E1-PROBES\`
- `tasks/archive/feat-se2a3-unix-integration-1219-1824.md`
- `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
- `tasks/archive/docs-se2a2-consolidation-1219-1402.md`

Verify reference locations and revision identity before editing. Reuse your native Linux worktree and existing Cargo cache.
## Env:
git version 2.39.0.windows.1 in Terminal app

## 1. Resolve the architectural causes

Address all B1–B13 findings and the additional in-scope deficiencies in your evaluation's obligation closure table.

Do not treat them as independent patches where they share an underlying lifecycle defect.

Before editing, establish a concise internal correction design covering:

- Per-dispatch identity established before worker execution.
- Custody visibility independent of successful `ExecResult` delivery.
- Registry lifetime independent of executor facade lifetime.
- Explicit ownership and state transitions across fork, transfer, panic, reclamation, abandonment and shutdown.
- Atomic admission closure.
- Observation-safe completion evidence retention.
- Progress isolation across Sessions.
- Bounded resources without silent ownership loss.

A per-dispatch record or equivalent mechanism is preferred over attempting to recover custody identity from a missing terminal result.

Preserve the approved executor-owned custody architecture and replaceable platform-independent boundary.

## 2. Implementation checkpoints

### A. Custody and dispatch lifetime

Resolve B1, B5, B8, B9 and B10.

Ensure that neither panic, facade destruction, report eviction nor failed transfer can erase outstanding custody or falsely release the Session barrier.

### B. Registry state and shutdown

Resolve B2, B3 and B6.

Distinguish terminal failure from successful reclamation.

Make abandonment explicit, observable and consistent across normal and exceptional states. Do not silently abandon resources or enable abandonment in production hosts.

### C. Unix ownership safety

Resolve B4 and B11.

Revalidate ownership before signalling, including escalation after a cached leader exit.

Handle enumeration failures conservatively. Preserve the existing host-wide foreign-reaper exclusion requirement; do not claim that revalidation alone eliminates every possible PID reuse race.

### D. Progress, Session guards and reporting

Resolve B7, B12 and B13.

Complete the approved mailbox boundary for all executors, including the mock.

Address snapshot throttling, structured resource reporting, attempt accounting, host-facing stream completeness and lower-bound wording identified in the evaluation.

## 3. Constraints

- No SE2b work.
- No production host enablement.
- No background job implementation.
- No dynamic deadline extension.
- No new dependencies without explicit approval.
- No weakening of accepted SE1, SE2a.1 or SE2a.2 guarantees.
- No second registered cleanup algorithm.
- No untracked reclamation threads.
- No automatic abandonment.
- Preserve existing user files.

If a correction requires materially changing the approved architecture, stop and present the contradiction before proceeding.

## 4. Verification

Reuse the independent adversarial probes as regression tests.

The original defect-reproduction assertions must be converted into assertions of correct behaviour. A passing probe must demonstrate the corrected invariant, not successful reproduction of the old defect.

Add deterministic tests for code-proven blockers that lacked executable probes.

Test exceptional paths, not only normal completion.

Run focused tests after each implementation checkpoint. Run the broader affected suites once after consolidation.

Do not repeatedly dispatch full CI for intermediate commits.

Dispatch unix-dev and full CI only after local verification passes at the final implementation revision. Stop polling after recording the run IDs.

## 5. Deliverables

Provide:

- Implementation commits organised by correction checkpoint.
- B1–B13 closure table with code references and regression evidence.
- Updated obligation closure table.
- Explicit ownership/state-transition description.
- Remaining limitations and deferred host gates.
- Local verification results and separate compilation/test timings.
- Exact final implementation SHA and CI run IDs.
- Flowork task record.

Push the corrected candidate, but leave it unmerged.

Report implementation completion, not independent acceptance. Final acceptance belongs to a separate evaluator.

## Requirements checklist

- [ ] Checkpoint A: B1, B5, B8, B9, B10 — per-dispatch identity, registry/facade lifetime, panic custody, observation-safe retention, transfer ordering/no hidden Drop.
- [ ] Checkpoint B: B2, B3, B6 — terminal failure vs reclamation, explicit abandonment all states, atomic admission/shutdown.
- [ ] Checkpoint C: B4, B11 — ownership revalidation before signalling/escalation; fail-closed enumeration.
- [ ] Checkpoint D: B7, B12, B13 — dispatch-keyed progress, MailboxSink for mock/all, snapshot throttle, structured failure/attempts, host stream summary/lower-bound wording, attach refusals.
- [ ] Reuse probes as corrected-invariant regressions; add deterministic tests for code-proven blockers and exceptional paths.
- [ ] Focused tests per checkpoint; broader affected suites once; local timings split compile/test.
- [ ] Update obligation closure table + archived task record; produce B1–B13 closure table, state transitions, limits/gates.
- [ ] Commit by checkpoint, push corrected candidate unmerged, dispatch unix-dev + full CI at exact final SHA and record run IDs without polling.

## Plan

Correction design: per-dispatch identity (`DispatchId`) carried in the request and recorded in registry entries; registry core kept alive by its reclaimer while unresolved entries exist; post-fork lease deposit guard + inert registry-owned leases; structured `CleanupFailure`; observation-acknowledged terminal retention; atomic closed check under entries lock; explicit abandonment transitions for pending/quarantine/terminal/supervised states; ownership revalidation before every signal; fail-closed `/proc`; Session MailboxSink for all executors, dispatch-keyed Unix mailbox, snapshot throttle, attach refusals and structured host stream reporting.
