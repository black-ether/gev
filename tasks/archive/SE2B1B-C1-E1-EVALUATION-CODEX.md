# SE2b.1b-C1-E1 — Windows ownership correction

**Not yet. Hold C2.** Evaluation complete. B1, B2 and B3 still have blocking ownership or panic failures. B6 substantially improved, but one of three default Windows runs failed. All three fresh-directory repeats passed, as did 48/48 serial Windows, 20/20 neutral custody and 450/450 AI library with fresh temporary storage. B4 and B5 remain separate C2 work. No consolidation.

Evaluated **335c6330a10f3e9843a919ec7591065d6e1695d9** on `feat/se2b1b-windows-process-supervision` against `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`. Original baseline `9f5356da324f454ef80ccf911dd4cd2056f07713`. Reviewed checkpoints `94eff41`, `9a2933f`, `4607d98` and `335c633` using the implementation spec, design evaluation, [E1](SE2B1B-E1-EVALUATION-CODEX.md), its probes and the three task records listed below. Lines refer to `ai/src/exec/windows.rs` at C1.

[Initial runs](SE2B1B-C1-E1-probes/results.txt) · [Isolated follow-ups](SE2B1B-C1-E1-probes/recheck.txt) · [Checks](SE2B1B-C1-E1-probes/checks.rs) · [Runner](SE2B1B-C1-E1-probes/run.py)

## B1 — Failed setup disposal loses the last owner

**Native counterexample.** In `refusal` a shut-down registry rejected admission. The protected stdout writer rejected close with error 6. Stdin closed. The writer remained valid and the parent could still peek. Cleanup reported Failed, with neither custody ID nor dispatch entry. Only unprotecting and manually closing the exact writer produced ERROR_BROKEN_PIPE. The existing cancellation test at 5134 also manually closes its residual.

At 1075–1113, `finish(self)` marks setup finished, returns only a diagnostic and drops the remaining inert owners. Drop on unwind ignores the same error. The refusal branch at 3141 has no reservation to receive a lease. Even after reservation, setup errors cancel it regardless of residuals. At 2221–2246 the job factory also discards the consuming close result on configuration failure. A rejected job close there could yield Complete for successful stdio cleanup. This last combination is a code finding, outside ordinary private-handle assumptions.

**Additional abort.** `prearm_double` arms the two existing seams for panic before arming and panic immediately before close. The second panic escapes setup Drop during unwind. The watchdog recorded **3221226505 (0xC0000409)** through `PrelaunchSetup::dispose`. This is deterministic fault injection. No spontaneous native exception is implied.

**What passed.** Setup starts before validation. In `early`, cancellation, expiry, overflow, relative application or cwd, invalid command or environment and closed admission each closed two handles. Missing executable returned error 2 and closed three. Both supplied values were invalid and every pipe was broken. The single move at 3247–3250 arms the lease before creation. The false return saves last error and ignores undefined outputs. Ordinary protected setup rejection after creation failure deposits a lease. However, 1715–1730 takes that lease out before potentially panicking disposal. A panic there leaves no lease for guard rollback.

Require a durable residual owner even when admission fails, retain setup through protected disposal and propagate configuration cleanup failures. Unresolved process and job Drop must stay inert.

## B2 — Emergency disposal falls outside protection

Confirmed-success Drop at 1867 only deposits. The active confirmed recovery is called by the test seam at 1949–1959. No ordinary production callback was added in that gap. Published Drop also deposits. The original probes now survive in individual watchdog jobs.

| Probe | Observed |
|---|---|
| `panic_unresolved` | Original payload, signalled exact suspended target, Failed with process and job, one process termination. Explicit Abandoned closed both without retry. |
| `double_panic` | Confirmed success then query panic, host exit 0 and Failed recoverable by dispatch. |
| `published_panic` | Both queries panicked, Failed with both handles open. The repository's distinct-message test also passed. |

**New blocking pair.** `emergency_close` injects a panic only on close of the captured process after positive proof. Both leaders signalled.

* Confirmed acquisition at 1799–1822 takes the lease into a local. The inner catch ends before `dispose_settled_handles`. The outer catch preserves the first payload but cannot restore the unwound local. Dispatch says Failed. Even explicit Abandoned leaves **both process and untouched job open**, with one process termination throughout. The guard has nothing to deposit. A surviving dispatch record alone cannot recover those handles.
* After publication at 3311–3334, emergency supervision returns successfully. Finalization outside the catch replaces “original published panic” with “secondary process close”. The published owner still deposits. Explicit abandonment closes the job while retaining the interrupted process. No termination retry occurred.

Keep the actual lease outside the entire protected operation, including post-proof disposal. Deposit on any secondary unwind and resume the original payload. No automatic abandonment was observed.

## B3 — In-place disposal improves retention but can still erase identity

At 734–818 and 868–889, confirmed close clears the slot. Interrupted and ambiguous states retain it and refuse blind retry. Initial close failure distinguishes a valid slot, ERROR_INVALID_HANDLE and an inconclusive probe. Proven loss precludes another close. This assumes exclusive ownership. A validity check alone cannot establish object identity after outside replacement.

**Blocking retry defect.** Revalidation of Rejected at 743–751 calls the boolean helper at 2331. Every failed query becomes IdentityLost. In `revalidate` a real protected event first returned Rejected(6). Simulating an inconclusive recheck with error 5 produced IdentityLost(6), owner empty, exact event still open. This fault models a non-invalid query error, without claiming Windows returned it naturally. The slot helpers treat this as released, allowing unproved disposal to pass settlement. Preserve ambiguity unless invalidity is established.

**Terminal custody.** `close_error` now returned failed cleanup and Unresolved for protected stdout and job. Both remained open after the abandonment request. The terminal hook reported both rejections. `terminal_panic` found the exact open process still in the borrowed lease alongside the job. At 1333–1408 and 1483–1499, failed terminal disposal panics with the residual in place. `custody.rs` 624–667 catches that panic and stores the same owner without retry or revision of recorded Abandoned. No further loss found in that borrowed transfer. B1 and B2 lose owners before it can help. Bounded accounting remains SE2b-R1 in 1e.

In `proof` both actual assignment states resolved, and cached attempts consumed neither another query nor a termination. The protected-job recovery regression passed. `reclaim` preserved exit 31 and reached Reclaimed after the fault cleared. Its two job calls preceded stable proof. These checks preserve the previously accepted behavior affected by the diff.

## B6 — Reliability remains unverified

Default Windows results were **47/48, 48/48, 48/48**. The first run at 6218 saw one job termination where `safely_settled_resources_are_disposed_exactly_once` expects zero. All five closes had passed. A scratch loop of 100 isolated repetitions passed. [Three additional default runs](SE2B1B-C1-E1-probes/fresh-parallel.txt) each passed 48/48 with fresh TEMP/TMP. The failure does not establish cross-test counter contamination. A nonzero or unavailable accounting sample can also drive termination at 2566–2603. The failing run lacks that sample.

The fixture mutex, reset at 556–594 and idle wait at 4458–4466 protect shared faults, barriers, captures and counters while preserving supervisor, observer and reclaimer concurrency inside tests. The reclaimer count starts inside the worker, after spawn, so zero alone cannot exclude a queued worker. A failed fixture can also leave a detached supervisor. In a [clean serial library run](SE2B1B-C1-E1-probes/clean-library.txt), cancellation failed opening its witness and the next two fixtures timed out waiting for reclaimer exit (447/450). Directory naming at 4146 reuses PID and counter with create_dir_all. Stale readiness is plausible but unproved. [Fresh storage](SE2B1B-C1-E1-probes/fresh-library.txt) passed 450/450. Verify worker startup and failure teardown and capture the accounting sample on the zero-call assertion before closing B6.

## Scope and reproducibility

The only shared diff is six lines under `cfg(all(test, windows))` at `custody.rs` 1667 for WindowsBackend worker lifetime. Runtime custody is unchanged. Closeout `c257d021431aa19d7a4166f3bcbccbcb0aa0af13` only archives the correction record. Both AI trees are `888e3630867dad5cd873b2758da75c0f1bcc8fd2`. No production edits, commit, CI, Unix rerun, merge, reader, combined supervision or host changes. Accepted ordinary behavior was covered by regression suites without repeating the earlier launch evaluation.

**C2 remains pending.** B4 reproduced a live unassigned leader with Some(0), reclamation without required exit code, and no use of the valid exact process after job loss. B5 reproduced empty observation becoming Reclaimed with invented exit evidence, zero emergency attempts and one cumulative attempt after inline plus reclaimer. Require positive observation, truthful live and exit evidence, independent valid-identity cleanup, post-create rollback protection and accurate Cleaning/attempt publication. Correct and re-evaluate C1 first.

Run on native Windows with cached dependencies from the repository root.

```powershell
python tasks/archive/SE2B1B-C1-E1-probes/run.py 335c6330a10f3e9843a919ec7591065d6e1695d9 --parallel
```

The runner exports AI under target and uses locked offline builds. Each independent probe runs in a fresh suspended host assigned to a kill-on-close watchdog before release. Inspect observations and individual exits. The first suite used the unmodified export. The retained runner combines focused reruns and separates case directories after a reused scratch directory caused error 183 in one no_kill repeat. The isolated recheck succeeded. The first library attempt had 184 sandbox-denied fixture failures. A restored archive retained old timestamps and Cargo reused a 464-test instrumented binary on the first retry. That run was discarded. Forced recompilation verified 450 tests. A preliminary injection build needed a test-only guard. Intermediate transcripts are retained in the probe directory.

Agent Codex  
Started 2026-12-20T18:23:21+08:00  
Completed 2026-12-20T18:35:08.1873536+08:00

## Original prompt

```text
# SE2b.1b-C1-E1 — Windows Ownership Correction Evaluation

## Objective

Independently verify closure of B1, B2, B3 and B6 from your SE2b.1b-E1 evaluation.

Evaluate the corrective diff and affected invariants only. Do not repeat the accepted native launch, containment and ordinary supervision evaluation.

B4 and B5 remain explicitly open for SE2b.1b-C2.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1b-windows-process-supervision`
- Original baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`
- Previously evaluated implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`
- Corrective implementation: `335c633`
- Documentation closeout: `c257d021431aa19d7a4166f3bcbccbcb0aa0af13`

Resolve and record the full corrective implementation SHA.

Checkpoint commits:

- `94eff41` — test isolation
- `9a2933f` — prelaunch setup ownership
- `4607d98` — panic-safe cleanup
- `335c633` — disposal ownership and regressions

## Required references

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/fix-windows-resource-ownership-1220-1729.md`
- `tasks/archive/feat-se2b1b-windows-process-supervision-1220-1636.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`
- Your original SE2b.1b-E1 evaluation.
"C:\Users\ncode\scripts\gev\tasks\archive\SE2B1B-E1-EVALUATION-CODEX.md"

Original independent probe artifacts:

- `tasks/archive/SE2B1B-E1-probes/run.py`
- `tasks/archive/SE2B1B-E1-probes/checks.rs`
- `tasks/archive/SE2B1B-E1-probes/fixture.rs`
- `tasks/archive/SE2B1B-E1-probes/results.txt`

## A. B1 — Prelaunch setup ownership

Review PrelaunchSetup from execute_process entry through acquisition transfer.

Verify:

- Every early return disposes or accountably retains supplied standard handles.
- Setup failure and pre-arming unwind cannot orphan resources.
- Ownership transfers exactly once.
- No false Complete result with unresolved disposal.
- Native creation failure ignores undefined outputs.
- Registry admission refusal combined with disposal failure retains actual accountable ownership.
- No destructive Drop of unresolved process or Job Object ownership.

Rerun the original early probe and add a focused admission-refusal plus close-failure probe if not already covered.

Require actual handle and broken-pipe evidence, not just counters.

## B. B2 — Panic-safe cleanup

Verify that AcquisitionGuard Drop no longer initiates active process supervision.

Trace confirmed-acquisition and post-publication unwind paths.

Establish:

- Actual ownership survives normal and emergency cleanup panics.
- Secondary panic does not abort the host.
- Original panic payload is preserved.
- Residual resources enter accountable custody.
- Dispatch identity remains recoverable.
- No hidden termination retry or automatic abandonment.

Rerun panic_unresolved, double_panic and published_panic under isolated watchdogs.

## C. B3 — Disposal ownership

Review the new close-outcome model and in-place lease disposal.

Verify correct treatment of:

- Confirmed close.
- Rejected close with retained identity.
- Genuine identity loss.
- Ambiguous or interrupted disposal.

Establish that:

- Actual resource ownership is not removed before the disposal outcome permits it.
- Rejected native close retains the handle.
- Panic before close retains the handle.
- Ambiguous close does not permit blind stale-handle retry.
- Terminal residual retention preserves actual ownership through the accepted borrowed-hook contract.
- Unproved disposal cannot produce false Complete or Reclaimed.
- Recorded abandonment remains distinct from reclamation.
- Cached process proof prevents repeated termination during disposal recovery.

Rerun close_error and terminal_panic.

Inspect terminal retention for unaccounted resource loss. Full bounded terminal-retention accounting remains SE2b-R1 in 1e.

## D. B6 — Test isolation

Review fixture serialization and Windows-test-only reclaimer lifecycle accounting.

Verify:

- Fault switches, barriers, counters and captures cannot cross fixture boundaries.
- Reclaimer activity from a completed fixture cannot contaminate the next fixture.
- Internal concurrency within individual tests remains meaningful.
- Default test execution does not depend on external --test-threads=1.

Run the default parallel Windows suite three times and the serial focused suite once.

## E. Regression and scope verification

Rerun the relevant original independent probes against the exact corrective revision.

Where source locations changed, adapt scratch-only probe instrumentation without weakening assertions.

Distinguish:

- B1/B2/B3/B6 closure.
- Previously accepted behaviour preserved.
- Known B4/B5 failures intentionally remaining.

Do not treat a probe's successful execution as proof that every observed invariant passed.

Verify:

- Neutral custody regressions.
- Relevant AI library regressions.
- Shared custody runtime behaviour unchanged.
- custody.rs modifications restricted to Windows-test-only accounting.
- Closeout c257d02 is documentation-only.

No full CI dispatch or Unix rerun is required unless shared runtime changes are discovered.

## Deliverable

Produce `SE2B1B-C1-E1-EVALUATION-CODEX.md` containing:

- Accept / Not-yet verdict for C1 only.
- Exact evaluated revision.
- B1/B2/B3/B6 closure evidence.
- Independent native probe results.
- Any newly discovered blocking ownership defects.
- Parallel test reliability evidence.
- Remaining B4/B5 obligations.
- Readiness for SE2b.1b-C2.

Preserve any additional probe sources and results.

## Scope restrictions

No production changes, merge, B4/B5 implementation, reader implementation, combined supervision or host enablement.

Acceptance of C1 authorizes proceeding to C2, not consolidation of SE2b.1b.
```


