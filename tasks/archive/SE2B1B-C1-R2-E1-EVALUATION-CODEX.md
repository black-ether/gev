# SE2b.1b-C1-R2-E1 — Continuous ownership evaluation

**Evaluation done. C1 verdict — Not yet. Hold C2.** B1 still loses the actual owner on two setup unwind paths. B6 has a reproducible cross-fixture assertion race. B2 and B3 pass this review. B4/B5 remain open for C2. No consolidation or host approval.

Evaluated `68ed32f8264df88093a5448adbcad8a74f9b71d3` on `feat/se2b1b-windows-process-supervision`. The immediate child `04e3b689b6b7a9d6243f98e534b354efb76402dd` only archives and updates [Pi’s c2r2 task record](fix-se2b1b-c2r2-ownership-1220-1841.md). Both AI trees are `83bf7626aae96e6cf95973ecc605a936bf867561`. The filename refers here to C1-R2. All source lines below refer to R2 in `ai/src/exec/windows.rs` unless indicated.

Three default parallel Windows runs and one serial run passed 59/59 each. Neutral custody passed 20/20 and the AI library passed 461/461 with isolated storage outside the sandbox. Added only this investigation and [native evidence](SE2B1B-C1-R2-E1-probes/). No production changes or commit.

## B1 — Two blocking unwind paths

1. **An admitted job escapes custody.** At 2814–2832 the factory owns the new job locally through configuration and its first close. On ordinary rejection it returns the owner in `JobSetupFailure`. On panic it never gets to return that value. Using just the existing configuration-error and before-close seams, `job_gap` caught the close panic. Both supplied handles closed, dispatch was absent, and the captured job at 0x180 still answered an accounting query with zero active processes. Setup Drop saw no remaining fields and cancelled admission. Only the probe’s saved raw value allowed manual cleanup. Install the job in guarded setup before configuration and keep it there across all potentially unwinding disposal. Require dispatch recovery of that same interrupted job.
2. **Pre-reservation unwind has no recipient.** At 1485–1507 Drop catches a second panic, but its residual transfer requires an admission. A scratch panic immediately before reserve with protected stdout left stdout open and stdin closed. Adding the before-close panic left both open. Both runs propagated the original pre-reservation panic with no dispatch and no return value. The inert fields then disappear. This is injected unwind evidence, not a claim of spontaneous native failure. Arrange a caller-accessible owner before this boundary that survives unwind, including failed or interrupted disposal. Preserve the original payload without bypassing admission, inventing a reservation or retaining resources globally.

[Sources](SE2B1B-C1-R2-E1-probes/extra.rs) · [Injection sites](SE2B1B-C1-R2-E1-probes/additional.py) · [Observations](SE2B1B-C1-R2-E1-probes/additional.txt)

### Ownership transitions checked against Pi’s audit

| Transition | Owner and resulting evidence |
|---|---|
| Entry, validation, cancellation, deadline | The by-value spec owns stdio through the initial clock read. Setup takes both before validation (3693–3802). Early ordinary exits close both and break the output pipe. Borrowed disposal and resolution (1403–1483) retain fields on error or panic. Ordinary return can move them to the caller. Unwind has the gap above. |
| Admission, job and attributes | Successful reserve attaches the reservation, prepared deposit and empty lease to setup. Refusal creates none. Job creation failure leaves stdio there. Configured or returned rejected jobs join setup. Attribute storage owns its list independently. Inheritance, attribute or stop failure resolves setup in place. Protected configuration and attribute failures reached Failed custody in the repository tests. |
| Reservation and arming | With residuals, setup moves a real lease to the prepared deposit and marks the reservation before release (2113–2146). Cancellation checks the lease it receives, so it cannot detect the factory-local job. Clean setup cancels. The admitted move at 3888 transfers stdio, job and reservation to the armed guard before native acquisition. |
| Acquisition | The slot owns output storage. Before attempt, unwind disposes setup under protection. Unknown attempt never interprets outputs or claims clean no-spawn. False saves last error and ignores both outputs. Failure rollback borrows the lease (2228–2278), so Drop can deposit after panic. Missing executable gave error 2 and three closes. In the separate native failure panic probe, dispatch was Failed, stdout and job closed, interrupted stdin stayed open even after explicit abandonment and triggered the terminal retention diagnostic. |
| Success and publication | Success installs process and thread by field writes before capture or callbacks. Guard, then published owner, retain lease, reservation and prepared deposit. Confirmed or published Drop deposits residuals. Active confirmed emergency handling is exercised by the post-success test seam. No ordinary callback intervenes there. The defensive missing-deposit forget branches would provide no accessible custody. I found no paired-owner transition reaching them. |
| Supervision and custody | The supervisor borrows through assignment, resume, waiting and finalization. Clean proof plus disposal allows release. Unresolved work transfers through settlement to custody. Secondary panic deposits the same lease. Registry settlement is a separate handoff to `LeaseOwner` before borrowed hooks (`custody.rs` 1372 onward). Terminal hook panic retains the owner. |

### Caller-owned residual contract

`WindowsProcessRun.setup_residual` contains a move-only lease with inert Drop (1869–1932). The ordinary contract works for this private slice if the caller retains the result. The corrected refusal probe checked equality with the actual protected writer, absent custody and live pipe. After unprotect, borrowed `dispose` emptied the owner and produced ERROR_BROKEN_PIPE. The original replay manually closes the writer, so only the additional probe establishes caller recovery.

One invalid path and eight refused admissions held nine different writers simultaneously. Rejected explicit disposal retained each, and all nine closed individually after unprotect. Ignoring or dropping the result and unwinding after receipt both left an unprotected writer open. These are post-transfer caller failures. They differ from the two blockers where no caller receives the resource. Neither type enforces consumption. One residual per invocation gives no cumulative bound.

**Before SE2b.1e or host use**, require a responsible owner through result extraction, failed sends, cancellation and caller unwind. Bound aggregate retention and apply backpressure before accepting more resources. Track handles, failures and terminal retention through shutdown, preserve uncertainty without blind retry, and exclude outstanding owners from clean-baseline claims. Exercise ignored results, repeated refusals and failed handoffs. A must-use warning alone cannot secure unwind. No host implementation is required for this review.

## B2 — Complete protected cleanup passes

At 3364–3377 the same mutable lease spans proof, disposal and disposition adjustment. Normal supervision, confirmed recovery (2363) and published recovery (3946–3970) keep the owning object outside the catch. The backend attempt borrows from custody. A cached proof skips fresh termination. Explicit abandonment below was requested by the probe after inspecting Failed status.

| Watchdog case | Native observation |
|---|---|
| prearm_double and prearm_capture | Original before-arming panic survived. Failed held stdin, stdout and job. Explicit release closed both streams and retained the interrupted job. |
| panic_unresolved | Original confirmed payload, signalled suspended target, both handles open, one direct termination. Explicit release closed both without another kill. |
| double_panic and published_panic | No abort. Distinct secondary query panic probes recovered the original confirmed and supervision messages. Both handles were open at Failed and closed through dispatch-based explicit release in both cases. |
| emergency_close | Both leaders signalled. Confirmed preserved the acquisition panic and published preserved “original published panic”. Failed had both handles. Explicit release closed the untouched job while the interrupted process remained retained. Direct/job termination totals stayed 1/0 and 0/0 respectively. |

No automatic abandonment observed before inspection. The separate native-failure case above never acquired a process. [Replay](SE2B1B-C1-R2-E1-probes/suites.txt) · [Distinct payload checks](SE2B1B-C1-R2-E1-probes/payloads.rs) · [Follow-up results](SE2B1B-C1-R2-E1-probes/follow.txt)

## B3 — Evidence and disposal pass

At 965–1045 and 2922–2938, positive validity allows retry after rejection only under exclusive ownership. It cannot detect arbitrary replacement. Explicit invalidity clears identity. Revalidation after rejection 6 with query error 5 produced Ambiguous with the same open handle. Interrupted and ambiguous states suppress further native closes. Protected stdio and job stayed open with failed cleanup. The positive recovery and stale-value tests passed. Terminal panic retained the exact borrowed field and job. The consuming ordinary close helper cannot return an owner on failure and should stay out of residual-bearing paths.

At 3092–3143 an invalid membership result probes each identity separately. Only independently invalid fields are lost. With both handles valid and again with one inconclusive query, the membership probe retained both, stayed AttemptedUnknown and Unresolved, then recovered actual nonmembership and reclaimed. Real assigned and unassigned cases resolved correctly. Cached proof consumed neither a new query fault nor another termination.

## B6 — Improved isolation with a remaining assertion race

Reclaimer and supervisor guards enter before spawn (`custody.rs` 792–820, Windows 4934–4951). Startup refusal drops the guard, as does a failed spawn’s discarded closure. Startup refusal was exercised, OS thread exhaustion was not forced. Normal supervisors join. Unwind cancels registered controls, releases the barrier and waits for worker counts. The next fixture checks idle before full reset. A forced fixture panic with a live barrier-blocked supervisor left zero supervisors and reclaimers at next entry. Teardown waits for accounting even when a join handle is dropped. Test registry abandonment is cfg(test) only. Exclusive directory creation retries collisions for helper and case paths. Supervisor, observer and child concurrency remains inside the fixture lock.

**Reproduced false failure at 7413–7418.** The teardown test drops the fixture lock, then asserts the global supervisor count is zero. Scheduling a second valid fixture in this interval gave `previous worker finished=true global=1` and the unchanged assertion failed. The new fixture owned the lock and its own live supervisor. This is a test race, with no evidence of a leaked previous supervisor. Check completion by worker identity or under the original lock before release. Keep the interleaving as a regression. [Scheduling harness](SE2B1B-C1-R2-E1-probes/lifecycle.py) · [Unwind probe](SE2B1B-C1-R2-E1-probes/lifecycle.rs) · [Transcript](SE2B1B-C1-R2-E1-probes/teardown.txt)

The revised exactly-once assertion (6866 onward) checks five distinct close observations and five calls, zero direct kills, one local observation per job kill, at most one initial job kill and no signal-plus-zero or subsequent kill. All 100 isolated repetitions passed. Observed signal with one active member permits initial termination.

## Scope, regressions and reproduction

Compared the revisions and references listed in the prompt, including the original foundation and borrowed-hook records. From the original baseline the only custody change is Windows-test worker accounting. The production spawn closure still calls the same reclaimer. R2 changes only Windows supervision, that accounting and the task record. No Unix run or CI dispatch.

B4/B5 remain observable. A live unassigned leader reported zero members, unavailable exit code allowed reclamation, and job loss left a valid process live. Empty observation became Reclaimed with invented exit evidence. Emergency attempts showed zero and inline plus reclaimer showed one. Keep those corrections separate.

Run [run.py](SE2B1B-C1-R2-E1-probes/run.py) with the full R2 SHA and `--parallel` from the repository root, then [additional.py](SE2B1B-C1-R2-E1-probes/additional.py) without arguments. Pass its printed `target/e1-…` directory to [follow.py](SE2B1B-C1-R2-E1-probes/follow.py) then [lifecycle.py](SE2B1B-C1-R2-E1-probes/lifecycle.py). Each probe runs in a fresh case directory under a kill-on-close outer job with a timeout. Scratch builds append tests and inject only the recorded faults or scheduling. Both prior probe directories are inputs.

The original quota check queried an already disposed job and got error 6. A separate observer duplicate verified error 1816 on assignment, no resume, target signal and zero members. Tree, inheritance, exit-bit, restrictive parent and final gate probes passed. The lifecycle harness initially required a channel type annotation, corrected before execution. Its final assertion failure is intentional evidence. Sandbox library runs failed 184 tests at the default storage location and 41 with redirected storage due to permissions. The [clean library rerun](SE2B1B-C1-R2-E1-probes/library.txt) used the identical AI tree with fresh GEV_TMP_DIR, TEMP and TMP outside sandbox restrictions.

Codex · Started 2026-12-20T19:10:32+08:00 · Completed 2026-12-20T19:20:28+08:00

## Original prompt

# SE2b.1b-C1-R2-E1 — Continuous Ownership Evaluation

## Objective

Independently evaluate closure of the remaining B1, B2, B3 and B6 findings from SE2b.1b-C1-E1.

Verify continuous actual resource ownership across setup, admission, acquisition, cleanup, disposal and unwind.

B4/B5 remain intentionally open for C2.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1b-windows-process-supervision`
- Original baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`
- Original implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`
- Previously rejected C1: `335c6330a10f3e9843a919ec7591065d6e1695d9`
- R2 implementation: `68ed32f8264df88093a5448adbcad8a74f9b71d3`

Resolve the documentation closeout revision and verify it is documentation-only.

The R2 archive filename uses c2r2, but this assignment evaluates C1-R2. B4/B5 have not been implemented.

## Required references

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/SE2B1B-E1-EVALUATION-CODEX.md`
- `tasks/archive/SE2B1B-C1-E1-EVALUATION-CODEX.md`
- `tasks/archive/fix-se2b1b-c2r2-ownership-1220-1841.md`
- `tasks/archive/fix-windows-resource-ownership-1220-1729.md`
- `tasks/archive/feat-se2b1b-windows-process-supervision-1220-1636.md`
- `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`

Independent probe artifacts:

- `tasks/archive/SE2B1B-E1-probes/`
- `tasks/archive/SE2B1B-C1-E1-probes/`

## A. Continuous ownership audit

Review Pi's ownership-transition audit against the actual corrective source.

For each affected transition, establish the actual resource owner before the operation and after success, failure or unwind.

Verify:

- Prelaunch setup owns supplied resources from function entry.
- Setup disposal borrows the owner.
- Job configuration failure retains actual residual ownership.
- Existing reservations are not cancelled while residual ownership remains.
- Confirmed native creation failure ignores undefined outputs.
- Acquisition failure disposal cannot lose the lease during panic.
- No error diagnostic substitutes for an actual resource owner.

Audit adjacent transitions, not only the previously failing probe paths.

## B. Caller-owned setup residual

Specifically evaluate:

- `WindowsProcessRun.setup_residual`
- `WindowsSetupResidual`
- `WindowsSetupResidual::dispose`
- Their ownership, Drop and caller contracts.

Verify that admission refusal with rejected disposal returns the actual retained handle and that explicit disposal can subsequently close it.

Investigate:

1. Ordinary failure before reservation.
2. Registry admission refusal.
3. Panic before reservation with disposal failure or secondary disposal panic.
4. Caller unwind after receiving residual ownership.
5. Caller dropping or ignoring the execution result.
6. Repeated admission refusals with retained residual resources.

Distinguish a valid explicit caller-ownership contract from an ownership gap.

The per-result residual bound is not a cumulative retention bound.

Determine whether caller obligations are sufficiently enforceable for this private process-supervision slice and identify any mandatory integration obligations for SE2b.1e or host enablement.

Do not require speculative host implementation now. However, do not accept a current path that loses the actual owner before it can reach the caller.

No invisible global retention, fabricated reservation or admission bypass.

## C. Complete panic protection

Review `cleanup_and_finalize_windows_lease` and all affected callers.

Verify that the actual lease remains outside the complete potentially unwinding operation, including post-proof disposal and finalization.

Rerun:

- `prearm_double`
- `panic_unresolved`
- `double_panic`
- `published_panic`
- `emergency_close`, both confirmed and published cases

Establish:

- No host abort under the injected secondary panic.
- Original panic payload preserved.
- Actual residual process and job handles retained.
- Dispatch recovery reaches the real lease.
- No automatic abandonment.
- No repeated termination after positive process proof.

Check native creation failure followed by disposal panic separately.

A surviving Failed record without actual ownership is insufficient.

## D. Disposal evidence

Review `HandleIdentityProbe` and all affected close/revalidation paths.

Verify:

- Positive validity permits a rejected-close retry under exclusive ownership assumptions.
- Explicit invalid-handle evidence permits identity-loss classification.
- Inconclusive query failure retains ownership and uncertainty.
- Ambiguous or interrupted disposal cannot blindly retry.
- Cached process proof remains independent of disposal.
- Terminal borrowed-hook failure retains the actual owner.

Rerun `revalidate`, `close_error` and `terminal_panic`.

Audit the newly changed assignment-membership recovery path for unintended evidence or ownership regressions.

## E. Fixture lifecycle

Verify that Windows-test-only worker accounting starts before spawn and rolls back on failure.

Inspect supervisor and reclaimer teardown under both successful and failed fixtures.

Establish:

- No queued-but-unaccounted worker.
- No detached supervisor contaminating subsequent fixtures.
- No premature seam reset.
- Unique directory creation without inherited readiness files.
- Meaningful internal concurrency preserved.
- Fixture-only abandonment does not affect production behaviour.

Review the revised exactly-once disposal assertion.

A legitimate initial termination may be permitted when positive proof has not been established. Unattributed termination or repeated termination after proof must still fail.

Run the default parallel Windows suite three times and the serial focused suite once.

## F. Independent regression verification

Rerun relevant original and C1-E1 probes against the exact R2 revision.

Use isolated watchdogs and fresh scratch directories.

Inspect actual handle observations, panic payloads, ownership and cleanup evidence rather than relying on exit codes.

Run neutral custody and relevant AI library regressions.

Confirm:

- Shared custody runtime unchanged.
- custody.rs changes restricted to Windows-test-only lifecycle accounting.
- No unrelated implementation scope expansion.
- B4/B5 remain explicitly open.

No full CI dispatch or Unix regression run unless shared runtime changes are discovered.

## Deliverable

Produce `SE2B1B-C1-R2-E1-EVALUATION-CODEX.md` containing:

- Accept / Not-yet verdict for C1.
- Exact evaluated revision.
- Structural ownership audit.
- Caller-owned residual assessment.
- B1/B2/B3/B6 closure evidence.
- Independent native probe results.
- Any remaining blocking ownership defects.
- Mandatory deferred integration obligations.
- Readiness for C2.

Preserve new probe sources and observations.

## Scope restrictions

No production changes, merge, B4/B5 implementation, reader implementation, combined supervision, shell transport or host enablement.

Acceptance authorizes C2 only, not consolidation of SE2b.1b.

