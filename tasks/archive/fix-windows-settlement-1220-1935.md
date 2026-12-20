# SE2b.1b ownership, settlement and accounting

**Done.** Two recoverable Windows checkpoints on `feat/se2b1b-windows-process-supervision`. Independent acceptance remains pending.

| Revision | SHA |
|---|---|
| Consolidated baseline | `9f5356da324f454ef80ccf911dd4cd2056f07713` |
| Starting R2 implementation | `68ed32f8264df88093a5448adbcad8a74f9b71d3` |
| Starting branch tip | `04e3b689b6b7a9d6243f98e534b354efb76402dd` |
| A | `c51de434e2ff5f34b853de3b53fc5e9ee82e541b` |
| B and final tested implementation | `de517d7166d05bcec96ff0065d7e240a307854bb` |

## Changes and evidence

Only `ai/src/exec/windows.rs` changed outside this record. The starting tree had only the untracked independent evaluations and probes. Verified the supplied ancestry and preserved those files.

- [x] **B1**. `execute_process` borrows the caller's one-shot spec. The same stdio slot survives both refusal and unwind without a return value or reservation. Guarded setup owns the new job before hooks and configuration. Eight early exits closed two handles each, missing executable closed three. Protected stdout survived both pre-reservation panics with the original payload and no dispatch. Interrupted stdin also stayed owned. Explicit refusal recovery broke the pipe. Nine simultaneous writers recovered. In `job_gap`, Failed dispatch reached the identical interrupted job through explicit abandonment without a second native close.
- [x] **B2–B3**. Audited guarded acquisition, publication, emergency finalization, deposit and terminal disposal. Unknown output stays unadopted. Confirmed and published secondary query or close panics preserved original payloads and actual owners. Protected closes stayed unresolved. Revalidation error 5 after rejection 6 stayed ambiguous. Interrupted handles stayed retained. Membership recovered after inconclusive probes. Cached proof consumed no new query or termination.
- [x] **B4**. `cleanup_windows_lease` distinguishes job membership, exact signal and required unassigned exit code. Reduced rights gave error 5 in both modes. A live unassigned process with an empty job reported unknown members. Missing code retained the signal and unresolved custody with SpawnFailed frozen. Job loss after creation produced OwnershipLost, one exact process kill, zero job kills and no live leader or retry on abandonment.
- [x] **B5**. Empty observation remained residual with unknown exit and count. Empty and missing published leases reached Failed without rollback. `inline_cleanup` publishes Cleaning through the existing reservation. Normal and confirmed emergency paths counted one each. Interrupted inline plus published emergency counted two, as did inline plus successful reclamation. Cached observation and direct abandonment added zero. The persistent-failure test matched cumulative attempts to actual calls including the authorized final pass. Signalled-leader polling slept within the 10 ms slice and original 500 ms deadline.
- [x] **B6**. Teardown checks the previous worker's channel and join. The forced interleaving observed previous worker finished and global count one. Failed fixture unwind left zero workers. The first B run failed three tests due to missing resets of new counters and a two-second queue timeout. Unified fixture counter resets and verified mutex contention directly, allowing concurrent fixtures time to queue. Focused reruns passed 60/60 at A and 65/65 at B.

## Final verification

- [x] Locked offline Windows tests passed 65/65 three consecutive default runs and serial, neutral custody 20/20, default AI library 467/467 and SE1 shell 44/44. AI all-targets check and Git diff checks passed. The shell target emitted eight existing unused-result warnings.
- [x] Reused all three evaluations in scratch storage with the borrowed interface, corrected quota observer, fault injections and scheduling harness. Verified discovery and source blob `5fa4acc3118c18d405ad92756adef4ea6de5ad39` against B. Used unique fixtures and bounded kill-on-close watchdogs. Inspected 32 case outcomes including 100 isolated disposal repetitions. Five tree cases started with three verified live processes each, ended with zero active and one attempt each. All witnesses eventually signalled. One timeout witness was still unsignalled at return. Quota rejection 1816 prevented resume. Restricted inheritance, exit bits, restrictive parent and final control gates passed.

## Remaining obligations

SE2b.1e must retain actual owners across cancellation, failed handoffs and caller unwind, bound aggregate retention and apply backpressure before accepting resources. Deliberately dropping the caller slot left the writer open in both negative controls. Track unresolved and terminal-retained resources separately from abandonment through shutdown, preserve dispatch access and diagnostics, and withhold clean-baseline claims until accounted for. Complete SE2b-R1 and the mixed stability experiment later. Host enablement still requires reverse-inheritance protection across all launchers. No shared runtime change, Unix rerun, CI dispatch, merge or host enablement.

Codex started 2026-12-20 19:35:01 +08:00 and completed 2026-12-20 19:50:03 +08:00.

Archive `tasks/archive/fix-windows-settlement-1220-1935.md`

## Follow-up

include my pasted text in the commit at the end

## Original prompt
bypass flowork original prompt saving, i'll pasted in the prompt myself during the task, you can only leave task record and focus on the fix

# SE2b.1b — Final Ownership, Settlement and Accounting Corrections

## Objective

Complete all remaining SE2b.1b blockers identified in your three independent evaluations.

You are now the implementation agent.

Complete the remaining C1 corrections and the planned C2 corrections within one session, using two independently recoverable implementation checkpoints.

Preserve all previously accepted Windows supervision behaviour.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1b-windows-process-supervision`
- Consolidated baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`
- Original implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`
- C1 implementation: `335c6330a10f3e9843a919ec7591065d6e1695d9`
- Latest R2 implementation: `68ed32f8264df88093a5448adbcad8a74f9b71d3`
- R2 documentation closeout: `04e3b689b6b7a9d6243f98e534b354efb76402dd`

Continue on the existing branch. Verify the working tree and revision ancestry before editing.

Preserve existing independent evaluation artifacts.

## Required references

Read these exact documents:

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/SE2B1B-E1-EVALUATION-CODEX.md`
- `tasks/archive/SE2B1B-C1-E1-EVALUATION-CODEX.md` L1-L66
- `tasks/archive/SE2B1B-C1-R2-E1-EVALUATION-CODEX.md` L1-L70
- `tasks/archive/fix-se2b1b-c2r2-ownership-1220-1841.md` L1-L234
- `tasks/archive/fix-windows-resource-ownership-1220-1729.md` L1-L155
- `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md` L1-L132
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md` L1-L150

Reuse existing independent probe artifacts:

- `tasks/archive/SE2B1B-E1-probes/`
- `tasks/archive/SE2B1B-C1-E1-probes/`
- `tasks/archive/SE2B1B-C1-R2-E1-probes/`

Do not reconstruct the entire project history or repeat previously completed architecture research.

## Checkpoint A — Finish C1

### A1. Job factory ownership gap

Correct the remaining factory-local Job Object ownership gap identified by `job_gap`.

Install the newly created Job Object into accountable guarded setup ownership before configuration or any potentially unwinding disposal.

Configuration failure followed by disposal panic must retain the actual interrupted job under the existing reservation.

Dispatch recovery must reach the actual owner.

### A2. Pre-reservation unwind ownership

Correct the remaining ownership gap before registry reservation.

Returning `WindowsSetupResidual` works only when execution returns normally. It cannot be the sole mechanism for preserving resources across unwind.

Establish a caller-accessible actual owner before the vulnerable boundary, surviving both ordinary failure and panic.

A caller-owned setup slot borrowed by the executor is a candidate design. Choose the smallest structurally sound private interface.

Requirements:

- Continuous ownership of supplied resources.
- Actual residual ownership survives pre-reservation panic.
- Secondary disposal panic cannot erase ownership or replace the original payload.
- No fabricated reservation.
- No bypass of closed admission.
- No invisible global retention.
- No blind stale-handle retry.
- No destructive Drop of unresolved process or job ownership.

Preserve ordinary admission-refusal recovery.

Document mandatory aggregate retention, backpressure, failed-handoff, caller-unwind and shutdown obligations for SE2b.1e.

Do not implement host integration or the complete SE2b-R1 accounting system now.

### A3. Fixture assertion race

Correct the teardown assertion that observes the global supervisor count after releasing the fixture lock.

Check completion under exclusive fixture ownership or by the identity of the specific worker.

Preserve the reproduced cross-fixture scheduling case as a regression.

Do not weaken fixture isolation or internal concurrency.

### A4. Focused verification

Reuse your existing native probes for:

- `job_gap`
- Pre-reservation panic with protected stdout.
- Pre-reservation panic with secondary disposal panic.
- Ordinary admission refusal and caller recovery.
- Fixture teardown interleaving.

Preserve accepted B2/B3 invariants.

Run focused tests and commit Checkpoint A before proceeding.

Record the exact checkpoint SHA and a concise progress record so the work remains recoverable if the session is interrupted.

## Checkpoint B — Complete C2

### B1. B4 — Truthful unassigned-process evidence

Correct all three remaining B4 findings.

1. An empty private Job Object must not establish zero live processes while an unassigned leader remains unconfirmed.

Report unknown when the count excludes an unconfirmed leader.

2. Preserve exact leader signalling independently of exit-code retrieval.

When the required uncontained-process exit-code evidence is unavailable, retain unresolved custody rather than claiming complete settlement.

Do not change the frozen terminal reason.

3. If Job Object identity is lost, use any independently valid exact unassigned process identity during the original authorized cleanup attempt.

Do not leave a terminable suspended process alive merely because the job identity was lost.

Preserve truthful OwnershipLost classification where required.

No PID retargeting, ambient-job termination or unauthorized abandonment retry.

Reuse `reduced_rights`, `no_kill`, `no_code` and `lost` probes.

### B2. B5 — Positive reclamation evidence

Correct empty unproved lease observation.

Require explicit established settlement proof before reporting Reclaimed.

An empty lease must not fabricate leader exit knowledge or zero active members.

Correct the defensive missing-lease fallback so it cannot roll back a dispatch after process creation may have occurred.

Preserve truthful unknown acquisition and residual ownership semantics.

### B3. B5 — Cleanup attempt accounting

Publish Cleaning and count every actual inline or emergency cleanup attempt exactly once using the existing custody contract.

Preserve cumulative attempt accounting across transfer to the reclaimer.

Verify:

- Normal inline cleanup.
- Confirmed-acquisition emergency cleanup.
- Published-process emergency cleanup.
- Inline cleanup followed by reclaimer recovery.
- Cached positive observation.
- Recorded abandonment.
- Existing authorized final reclaimer attempt.

Cached observation and direct terminal disposal must not manufacture cleanup attempts.

Do not redesign shared custody.

### B4. Persistent accounting failure pacing

Correct the busy-poll branch where a signalled leader causes timed waits to return immediately during persistent Job Object accounting failure.

Preserve the existing absolute settlement deadline and bounded polling policy.

No hard kernel or scheduler timing guarantee is required.

### B5. Focused verification

Reuse your independent B4/B5 probes.

Require actual observed evidence, not successful probe execution alone.

Commit Checkpoint B after focused verification.

## Final regression cycle

Run once after both checkpoints are complete:

- Default parallel Windows focused suite, three consecutive runs.
- Serial Windows focused suite.
- Neutral custody tests.
- AI library under default execution.
- SE1 shell regressions.
- AI all-targets compilation check.
- git diff --check.

Rerun the affected independent native probes from all three evaluations.

Reuse existing probe infrastructure, cached dependencies and build artifacts where safe. Verify test discovery and exact evaluated source.

Use bounded watchdogs and unique fixture storage.

If shared custody runtime behaviour changes, run affected Unix regressions on native WSL ext4. Windows-test-only changes do not require a Unix runtime rerun.

Do not dispatch full CI.

## Acceptance invariants

Before closeout, audit:

- Actual ownership exists before every potentially unwinding acquisition or disposal boundary.
- No resource disappears merely because an operation fails or panics.
- Original panic payloads survive secondary failures.
- Process settlement, disposal, identity evidence and custody release remain independent.
- No false Complete or Reclaimed.
- No repeated termination after positive process proof.
- No fabricated live counts or exit evidence.
- Accurate cumulative cleanup attempts.
- No automatic abandonment.
- No cross-fixture assertion race.

Do not claim independent acceptance of your own implementation.

## Deliverables

Archive a concise task record containing:

- Exact baseline and both checkpoint SHAs.
- Final tested implementation SHA.
- B1–B6 closure evidence.
- Native probe observations.
- Ownership interface rationale.
- Regression results.
- Remaining SE2b.1e and host-enablement obligations.
- Exact archive path.

Commit and push unmerged.

If interrupted, leave the latest completed checkpoint and an explicit remaining-work record.

## Scope restrictions

No named pipes, overlapped reader, combined supervision, shell transport, Session integration, host enablement, new dependencies or unrelated refactoring.

Do not reopen accepted architecture without concrete evidence of a blocking defect.

Do not implement SE2b-R1 terminal-retention accounting or the final mixed resource-stability experiment.

Stop after completing SE2b.1b corrections and verification.
