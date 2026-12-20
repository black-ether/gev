# fix-se2b1b-c2r2-ownership — task record

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-20T18:41:00+08:00 (2026-12-20T10:41:00Z)
- Completed: 2026-12-20T19:07:00+08:00 (2026-12-20T11:07:00Z)

## Report

- Outcome: done. B1, B2, B3 and B6 remaining C1-E1 findings are closed on
  native Windows. B4/B5 are intentionally untouched. No named pipes/overlapped
  reader, combined supervision, shell transport, Session/host change, new
  dependency, unrelated refactor or shared custody runtime redesign was added.
- Revisions:
  - Evaluated baseline: `335c6330a10f3e9843a919ec7591065d6e1695d9`.
  - Corrective implementation SHA: `68ed32f8264df88093a5448adbcad8a74f9b71d3`.
  - Original baseline `9f5356da324f454ef80ccf911dd4cd2056f07713` and original
    implementation `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec` unchanged.
  - Closing documentation commit: this task record's archive commit.
- Reference artifact availability: all required reference documents, task
  records, `SE2B1B-C1-E1-EVALUATION-CODEX.md`, all seven named C1-E1 probe
  artifacts and the retained C1-E1 probe transcripts are present. No missing
  artifact.
- What changed:
  - B1 (`ai/src/exec/windows.rs`): `PrelaunchSetup` now borrows disposal
    (`dispose`/`finish`) and retains actual `OwnedHandle` fields until close
    success or established invalidity; `resolve_failed`/`Drop` catch disposal
    panics and transfer residuals instead of losing them. After successful
    reservation, `PrelaunchSetup` attaches the `PreCreationOwnership`;
    `PreCreationOwnership::deposit_setup_residual` deposits residual setup
    into accountable quarantine and `cancel_no_spawn` refuses to cancel a
    reservation that still carries residual ownership. Admission refusal and
    pre-reservation failures return `WindowsSetupResidual` in
    `WindowsProcessRun.setup_residual` as an explicit caller-owned actual
    owner. `create_private_job` propagates Job configuration and rejected
    cleanup failures without discarding the residual Job handle.
    `AcquisitionGuard::confirm_failure_and_rollback` and Drop borrow the lease
    through potentially panicking disposal; a disposal panic preserves the
    original panic and deposits retained residuals through the guard's
    reservation/deposit.
  - B2 (`ai/src/exec/windows.rs`): new
    `cleanup_and_finalize_windows_lease` is the single complete cleanup
    operation (termination, waiting, Job accounting, exit observation,
    settlement classification, post-proof handle disposal and finalization)
    and borrows the lease. Normal supervision, confirmed-acquisition emergency
    unwind and published-process emergency recovery keep the actual lease in
    `AcquisitionGuard`/`PublishedProcess` outside the entire catch boundary.
    Secondary cleanup/disposal panics deposit the actual residual lease via
    the existing custody deposit sink (`PublishedProcess::
    deposit_residual_ownership` / guard `deposit_residual`) and resume the
    original payload; no automatic abandonment and no repeated termination
    after cached process proof. Destructors only deposit or perform protected
    proven-idle setup disposal; no destructor starts active supervision.
  - B3 (`ai/src/exec/windows.rs`): replaced boolean identity-loss
    classification with tri-state `HandleIdentityProbe`
    (`Valid`/`InvalidHandle`/`Inconclusive`). `OwnedHandle::
    try_close_in_place` permits retry only on positive validity, clears the
    field only on explicit `ERROR_INVALID_HANDLE`, and preserves the raw
    handle plus `Ambiguous { code, probe_code }` state (no blind retry) on
    inconclusive probes. The assignment membership recovery branch uses the
    same probe and preserves still-owned handles; only explicit invalid-handle
    evidence calls `mark_process_lost`/`mark_job_lost`. Consuming close/field
    removals in setup, Job configuration, native failure, normal/emergency
    cleanup, reclaimer disposal and terminal hooks were audited; all retain
    actual fields unless close success or explicit invalidity is established.
    Process settlement proof remains cached independently of disposal.
  - B6 (`ai/src/exec/custody.rs`, `ai/src/exec/windows.rs` tests):
    `ensure_reclaimer` enters test-only `ReclaimerGuard` before spawn/start
    seam, rolls it back on startup/spawn failure, and holds it until after
    `reclaimer_main` returns; workers drop the guard last. Windows tests track
    active supervisors/reclaimers, cancel registered supervisor controls and
    wait for supervisor/reclaimer completion before releasing the fixture lock
    or resetting seams; failed fixtures cannot leak detached workers.
    `temp_dir` and helper storage use unique `create_dir` retry paths with
    PID/nanoseconds/counter (never silently reuse), so readiness files cannot
    be inherited. The exactly-once test captures every Job termination's
    actual accounting observation (`leader_signaled`, `active`,
    `assignment`, `query_error`) and requires one local observation per call,
    permits at most one initial termination only when not positive
    leader/zero-active proof, and verifies no termination after proof.
    Registry test teardown abandons leftover outstanding entries so failed
    fixtures leave no quarantine-held reclaimer behind.
- Ownership-transition audit: recorded below before implementation.
- Admission-refusal residual ownership design: no-reservation residuals are
  returned as `WindowsProcessRun.setup_residual: Option<WindowsSetupResidual>`.
  The durable owner is a plain value moved to the caller (wrapping the
  `WindowsLease` of actual setup handles): capacity is bounded to one residual
  per execution result, lifetime is the caller's `WindowsProcessRun`, Drop is
  inert (never hidden destructive cleanup), and recovery is explicit via
  `WindowsSetupResidual::dispose` which borrows/mutates in place and retains
  handles on failure. It does not bypass closed admission, create an invisible
  global collection or fabricate a successful reservation; status lookup stays
  absent. With an existing reservation, the residual lease is deposited into
  that reservation's `Failed` quarantine and the custody id is returned;
  reservation cancellation is refused while residuals remain.
- Complete protected cleanup boundary: `cleanup_and_finalize_windows_lease`
  (cleanup proof + `dispose_settled_handles`) runs inside the protection at
  all three entry points (normal supervision, confirmed-acquisition unwind,
  published emergency recovery). The lease remains borrowed in its guard or
  published owner outside the catch; failure/panic leaves fields in place with
  `process_proved`/settlement facts preserved and deposits the same owner.
  Post-proof disposal never re-runs termination, and emergency recovery never
  records abandonment.
- Disposal revalidation semantics: positive `GetHandleInformation` evidence
  allows retry of a previously rejected close under the accepted exclusive
  ownership assumption; explicit `ERROR_INVALID_HANDLE` is the only
  identity-loss proof and clears the field without a stale close; any other
  query error (for example access denied/error 5) becomes `Inconclusive` /
  `Ambiguous`, keeps the actual raw handle and never retries blindly. A
  validity query is not claimed to prove object identity after arbitrary
  external handle replacement; process settlement remains separate from
  disposal.
- B1 reproduction and closure evidence:
  - Baseline `refusal`: Failed cleanup, `custody=None status=None`, writer
    remained open with no accountable owner. Corrective probe at `68ed32f`:
    Failed cleanup with `supplied child stdout disposal failed (Win32 error 6);
    handle identity retained`, status absent, writer open and peek alive;
    repo regression `admission_refusal_returns_caller_owned_setup_residual`
    also proves the caller-owned residual contains the actual open writer and
    closes it after unprotect with `ERROR_BROKEN_PIPE`.
  - Baseline `prearm_double`: exit `3221226505` (`0xC0000409`). Corrective
    probe: `survived prearm=true`, exit 0; repo regression
    `prearm_panic_with_disposal_panic_preserves_original_and_residuals`
    proves original panic text preserved, status Failed with token and actual
    stdin/stdout/job handles open before abandonment.
  - Baseline job configuration failure discarded close result; corrective
    regression `job_configuration_failure_with_rejected_disposal_retains_job`
    proves outcome propagates configuration plus cleanup failure, cleanup
    Failed, Failed custody token, and actual protected job open until
    recorded abandonment.
  - Setup-after-reservation regression
    `setup_failure_after_reservation_deposits_residual_custody` proves
    attribute-list failure with protected supplied stdout deposits actual
    residual under reservation instead of cancelling, cleanup Failed/token,
    and writer closed only after unprotect + recorded abandonment.
  - Native creation failure + disposal panic regression
    `native_creation_failure_with_disposal_panic_retains_residual` proves
    original disposal panic preserved, Failed custody retained, interrupted
    stdin handle remains open (no blind retry), independent stdout closed.
  - Existing native creation protected-settlement regression remains passing.
- B2 reproduction and closure evidence:
  - Baseline `emergency_close confirmed=true`: process and job both remained
    open even after explicit abandon because guard lost lease; corrective
    probe: original acquisition panic preserved, phase Failed, process=true
    job=true signal=true kills=(1,0) before abandon, then process=true
    job=false kills=(1,0) after abandon (job disposed; interrupted process
    close retained without retry).
  - Baseline `emergency_close confirmed=false`: reported
    `caught="secondary process close"` replacing original; corrective probe:
    `caught="original published panic"`, phase Failed, process=true job=true
    before abandon, kills=(0,0) preserved through abandonment.
  - Repo regression
    `emergency_post_proof_disposal_panic_preserves_original_and_retains_handles`
    exercises both confirmed and published post-proof close panics with real
    native process/job handles: original payload, Failed custody, actual both
    handles open before abandonment, no termination repeat after proof.
  - Existing panic_unresolved, double_panic, published_panic,
    terminal_panic and close_error probes all still pass (double_panic host
    survives with Failed quarantine; terminal_panic retains exact handle in
    borrowed lease; close_error both report Failed Unresolved with open
    handles).
- B3 reproduction and closure evidence:
  - Baseline `revalidate`: `Rejected { code: 6 }` then `IdentityLost { code: 6 }`
    with owned=false, open=true. Corrective probe:
    `Rejected { code: 6 } then Ambiguous { code: 6, probe_code: Some(5) }
    owned=true open=true`.
  - Repo regression `inconclusive_revalidation_preserves_open_handle_without_retry`
    proves raw preserved/open, one native close attempt only, repeated call
    returns same Ambiguous state with no close/probe retry.
  - Repo regression `explicit_invalid_handle_revalidation_prevents_stale_close`
    proves explicit `ERROR_INVALID_HANDLE` yields IdentityLost with raw
    cleared and close attempts unchanged (no stale close).
  - Existing protected close rejection/recovery, protected stdio/Job
    reclamation, proof/no-requery, and terminal panic regressions remain
    passing.
- B6 reproduction and closure evidence:
  - C1-E1 baseline had 47/48, 48/48, 48/48 with one exactly-once termination
    lacking local accounting sample, plus clean-library failure leaving
    reclaimer timeouts in next fixtures. The reclaimer guard previously
    entered inside the worker after spawn; unique temp dirs used
    `create_dir_all` with PID/counter.
  - Corrective lifecycle: guard before spawn and drop last; startup seam
    failure rollback tested; `fixture_teardown_cancels_and_joins_active_supervisors`
    proves an active supervisor is cancelled, barrier released, joined and
    counted complete before fixture teardown returns; fixture lock reset waits
    for all workers. `temp_dirs_are_uniquely_created_without_reusing_readiness`
    proves three same-tag dirs are distinct and a readiness file from the
    first is absent in later dirs.
  - Exactly-once test now captures actual accounting observation per Job
    termination and asserts observation/call equality and no repeated
    termination after proof. No local nonzero Job termination was observed in
    the corrective native runs (all exactly-once/100 isolated-repeat runs had
    zero terminations and zero observations); the capture seam makes any
    permitted transient initial termination observable and rejects unattributed
    counts/cross-fixture contamination. Assertion was not weakened.
- Native Windows verification at `68ed32f`:
  - `python tasks/archive/SE2B1B-C1-E1-probes/run.py
    68ed32f8264df88093a5448adbcad8a74f9b71d3 --parallel` exit 0:
    unmodified `exec::windows::` 59/59 three consecutive times, serial
    59/59, `exec::custody::` 20/20, all lib 461/461 serial; all E1 probes
    (`early`, `panic_unresolved`, `reclaim`, `lost`, `proof`, `close_error`,
    `empty`, `reduced_rights`) and injected cases (`no_code`, `no_kill`,
    `terminal_panic`, `published_panic`, `double_panic`, `emergency_close`,
    `isolated_repeat` 100/100, `revalidate`, `prearm_double`) inspected with
    actual handle observations above. `no_code`/`empty` still show the
    intentionally open B4/B5 baseline behavior.
  - Local default-parallel Windows focused suite: 59/59, 59/59, 59/59.
  - Local serial focused Windows suite: 59/59.
  - Neutral custody: 20/20.
  - AI library default execution: 461/461.
  - SE1 shell regressions: 44/44 (same pre-existing unused-`must_use` warnings
    in that test target).
  - `cargo check --manifest-path ai/Cargo.toml --all-targets --offline`:
    passed (same pre-existing se1_shell warnings only).
  - `git diff --check`: clean.
  - Fixture storage was uniquely created by construction (`create_dir` with
    fresh PID/nanos/counter) and runs required no manual temp cleanup.
  - Shared runtime custody was not changed: the only `custody.rs` change is
    `#[cfg(all(test, windows))]` worker lifecycle accounting around reclaimer
    spawn; Unix runtime is unchanged, so no native WSL ext4 regression run was
    required. No full CI dispatch for this Windows-private correction.
- Left over / remaining obligations:
  - B4 and B5 remain open for the separate C2 corrective assignment, exactly as
    evaluated: B4 unassigned-leader live count, missing exit-code success path,
    lost-job independent valid process identity use; B5 empty unproved lease
    observation reporting Reclaimed/invented exit evidence, missing-lease
    fallback, and Windows `begin_cleanup_attempt` cumulative-attempt accounting.
  - B4/B5 were not corrected or hidden; `no_code`/`empty` probe observations
    remain the baseline failing behavior.
  - No named pipes, overlapped reader, combined supervision, shell transport,
    Session changes, host enablement, new dependencies or shared custody
    redesign. No CI dispatch or merge; branch is committed and pushed
    unmerged for focused independent evaluation.
- Exact archive path:
  `tasks/archive/fix-se2b1b-c2r2-ownership-1220-1841.md`.

## Requirements checklist

- [x] Verify required reference artifacts availability.
- [x] A: Reproduce remaining 335c633 counterexamples with isolated watchdogs (refusal, prearm_double, emergency_close both cases, revalidate).
- [x] A: Produce concise ownership-transition audit before implementation.
- [x] B1: Continuous setup ownership (finish/Drop, job config failure, confirmed native failure, admission refusal residuals, reservation existing, do not cancel while residual, propagate job config cleanup failures, no lease take before panicking disposal, secondary disposal panic during unwind preserves original panic).
- [x] B2: Protect complete cleanup operation (termination, waiting, job accounting, exit observation, settlement classification, post-proof handle disposal, finalization); lease outside protected operation; borrow owner; preserve payload/facts/ownership on secondary panic; deposit unresolved ownership; no repeated termination after proof; no automatic abandonment; destructors never start active supervision; proven-idle setup disposal unwind-safe.
- [x] B3: Evidence-preserving disposal (positive validity, explicit invalid-handle, inconclusive query failure; only established invalidity proves identity loss; audit every consuming close/field removal).
- [x] B6: Fixture lifecycle reliability (worker startup before escape, spawn failure rollback, completion observed before reset, failed fixtures no detached supervisors/reclaimers, unique temp dirs, readiness not inherited; investigate exactly-once intermittent termination with accounting sample; meaningful concurrency).
- [x] F: Required regressions 1–14.
- [x] G: Native Windows verification probes/counterexamples, default parallel x3, serial focused, neutral custody, AI lib, SE1 shell, all-targets check, git diff --check; unique fixture storage by construction.
- [x] Archive corrective task record with all deliverable fields; commit and push unmerged.
- [x] Do not address B4/B5; preserve scope restrictions.

## Original prompt

```text
# SE2b.1b-C1-R2 — Continuous Windows Resource Ownership

## Objective

Close the remaining B1, B2, B3 and B6 findings from Codex's SE2b.1b-C1-E1 evaluation.

Do not address B4/B5 yet.

Correct the structural ownership boundaries rather than adding isolated patches to the newly reproduced failure branches.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1b-windows-process-supervision`
- Original baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`
- Original implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`
- Evaluated C1 implementation: `335c6330a10f3e9843a919ec7591065d6e1695d9`
- C1 documentation closeout: `c257d021431aa19d7a4166f3bcbccbcb0aa0af13`

Continue on the existing branch.

## Required references

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/SE2B1B-E1-EVALUATION-CODEX.md`
- `tasks/archive/fix-windows-resource-ownership-1220-1729.md`
- `tasks/archive/feat-se2b1b-windows-process-supervision-1220-1636.md`
- `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`
- SE2b.1b-C1-E1 evaluation report, 
"C:\Users\ncode\scripts\gev\tasks\archive\SE2B1B-C1-E1-EVALUATION-CODEX.md"

Independent corrective evaluation artifacts:

- `tasks/archive/SE2B1B-C1-E1-probes/run.py`
- `tasks/archive/SE2B1B-C1-E1-probes/checks.rs`
- `tasks/archive/SE2B1B-C1-E1-probes/results.txt`
- `tasks/archive/SE2B1B-C1-E1-probes/recheck.txt`
- `tasks/archive/SE2B1B-C1-E1-probes/fresh-parallel.txt`
- `tasks/archive/SE2B1B-C1-E1-probes/clean-library.txt`
- `tasks/archive/SE2B1B-C1-E1-probes/fresh-library.txt`

Verify artifact availability. Record missing artifacts rather than assuming their contents.

## A. Reproduce and audit before editing

Reproduce the remaining counterexamples at 335c633:

- refusal
- prearm_double
- emergency_close, both confirmed-acquisition and published cases
- revalidate

Use isolated watchdogs.

Before implementing corrections, produce a concise ownership-transition audit covering:

1. Supplied standard handles.
2. Prelaunch setup.
3. Registry admission.
4. Job creation and configuration.
5. Attribute-list setup.
6. Armed acquisition.
7. Confirmed native failure.
8. Confirmed native success.
9. Published process ownership.
10. Normal and emergency cleanup.
11. Disposal and terminal retention.

For each transition, identify the actual owner before the operation, the owner after success, and the owner after failure or unwind.

An error diagnostic, raw numeric handle or empty registry entry does not constitute accountable ownership.

## B. B1 — Continuous setup ownership

Correct PrelaunchSetup::finish, its Drop path, job configuration failure and confirmed native creation failure disposal.

Requirements:

- Retain the actual owner throughout potentially failing disposal.
- Do not consume setup ownership merely to return a diagnostic.
- Preserve unresolved resources when registry admission is refused.
- Preserve unresolved resources when a reservation already exists.
- Do not cancel a reservation while its residual resources still require custody.
- Propagate Job Object configuration cleanup failures.
- Do not take the acquisition lease out of its accountable owner before potentially panicking failure disposal.
- Prevent secondary setup-disposal panic from escaping during unwind.
- Preserve the original panic.

Admission refusal requires particular attention.

Prefer establishing admission before transferring disposable resources, or returning actual residual ownership through an explicit caller-owned mechanism.

If an alternative retention mechanism is necessary, establish its durable owner, capacity policy, lifetime and recovery semantics before implementation.

Do not introduce an unbounded invisible global collection, bypass closed admission, or fabricate successful reservation.

A narrowly necessary interface change within the private Windows adapter is acceptable. If the correction requires a material shared custody redesign, stop and report the boundary conflict.

## C. B2 — Protect the complete cleanup operation

Review both confirmed-acquisition and published-process emergency recovery.

The actual lease must remain outside the entire potentially unwinding operation.

The protected boundary must include:

- Termination.
- Waiting.
- Job accounting.
- Exit observation.
- Settlement classification.
- Post-proof handle disposal.
- Finalization.

Cleanup and disposal should borrow the owner rather than consume the only lease.

If secondary cleanup or disposal panics:

- Preserve the original panic payload.
- Preserve all actual residual ownership.
- Preserve established process settlement facts.
- Deposit unresolved ownership through the existing accountable mechanism.
- Do not repeat termination after positive proof.
- Do not automatically abandon.

Destructors must not initiate active process supervision.

Any destructor performing proven-idle setup disposal must also be safe against secondary unwind.

Do not solve panic safety by silently forgetting the actual owner.

## D. B3 — Evidence-preserving disposal

Replace boolean revalidation wherever it determines identity loss.

Distinguish:

- Positive validity evidence.
- Explicit invalid-handle evidence.
- Inconclusive query failure.

Only established invalidity may support identity-loss classification.

Access denied or other inconclusive errors must not erase ownership.

Preserve the actual retained resource and its uncertainty state without blind retry against a potentially stale handle.

Audit every consuming close and field-removal operation, including:

- Prelaunch setup.
- Job configuration failure.
- Native acquisition failure.
- Normal cleanup.
- Emergency cleanup.
- Reclaimer disposal.
- Terminal hooks.

Preserve the accepted exclusive-ownership assumptions. Do not claim that a validity query proves identity after arbitrary external handle replacement.

Keep process settlement independent of disposal.

## E. B6 — Fixture lifecycle reliability

Preserve the existing fixture serialization.

Correct worker lifecycle accounting so that a spawned-but-not-started reclaimer cannot be mistaken for an idle fixture.

Ensure:

- Startup is accounted for before the worker can escape fixture ownership.
- Spawn failure rolls back test accounting.
- Worker completion is observed before fixture reset.
- Failed fixtures cannot leave detached supervisors or reclaimers contaminating later tests.
- Temporary directories are uniquely created rather than silently reused.
- Readiness files cannot be inherited from earlier executions.

Investigate the exactly-once disposal test's intermittent job-termination count.
Capture the actual accounting observation that caused termination.

Do not weaken the assertion merely to make the suite pass. If termination is legitimate under the accepted settlement policy, revise the test to distinguish permitted initial termination from forbidden repeated termination after positive proof.

Preserve meaningful internal concurrency.

## F. Required regression evidence

Add or strengthen tests for:

1. Admission refusal with a real protected supplied handle.
2. Setup failure after reservation with unresolved disposal.
3. Job configuration failure combined with rejected disposal.
4. Pre-arming panic followed by disposal panic.
5. Confirmed native failure followed by disposal panic.
6. Confirmed acquisition followed by emergency post-proof disposal panic.
7. Published ownership followed by emergency post-proof disposal panic.
8. Original panic preservation in both emergency paths.
9. Actual process and job ownership retained after secondary panic.
10. Inconclusive revalidation preserving the actual open handle.
11. Explicit invalidity preventing stale close.
12. No repeated termination after positive process proof.
13. Worker startup and fixture failure teardown.
14. Unique temporary-directory creation.

Require actual native handle evidence where applicable.

A surviving dispatch record is insufficient if the actual resource owner has disappeared.

## G. Verification

On native Windows:

- Rerun the relevant original E1 probes.
- Rerun all relevant C1-E1 counterexamples.
- Run default parallel Windows tests three consecutive times.
- Run the serial focused Windows suite.
- Run neutral custody tests.
- Run the AI library under default execution.
- Run SE1 shell regressions.
- Run AI all-targets compilation check.
- Run git diff --check.

Use unique fixture storage by construction, not manual cleanup between runs.

For independent probes, inspect actual observations and resource ownership. Exit code zero alone does not establish closure.

If shared runtime custody changes, run affected native WSL ext4 regressions.

No full CI dispatch for a Windows-private correction.

## Deliverables

Archive a corrective task record containing:

- Exact evaluated baseline and corrective implementation SHA.
- Ownership-transition audit.
- B1/B2/B3/B6 reproduction and closure evidence.
- Admission-refusal residual ownership design.
- Complete protected cleanup boundary.
- Disposal revalidation semantics.
- Fixture lifecycle evidence.
- Native regression results.
- Remaining B4/B5 obligations.
- Exact archive path.

Commit and push unmerged.

## Scope restrictions

- No B4/B5 correction.
- No named pipes or overlapped reader.
- No combined supervision.
- No shell transport.
- No Session or host changes.
- No new dependencies.
- No unrelated refactoring.
- No shared custody redesign without explicit approval.

Stop after correcting the remaining C1 blockers.
```

## Log

- 2026-12-20T18:41:00+08:00: Created task record before reproduction runs; references and C1-E1 probe artifacts verified present.

## A. Baseline reproduction at 335c633

Required artifacts verified present under `tasks/archive/SE2B1B-C1-E1-probes/`
(`run.py`, `checks.rs`, `results.txt`, `recheck.txt`, `fresh-parallel.txt`,
`clean-library.txt`, `fresh-library.txt`, plus retained transcripts) and all
named references present. No missing artifact.

Reran `python tasks/archive/SE2B1B-C1-E1-probes/run.py
335c6330a10f3e9843a919ec7591065d6e1695d9` into fresh `target/e1-<uuid>`
storage with the probe's kill-on-close watchdog jobs. Observed:
- `refusal`: `Failed(CleanupFailure ... "prelaunch setup cleanup failed (Win32 error 6)")`,
  `custody=None`, `status=None`, `stdin=false writer=true peek=true`; manual
  writer close produced `ERROR_BROKEN_PIPE`. Owner lost.
- `prearm_double`: host exited `3221226505` (`0xC0000409`) from setup Drop
  during unwind.
- `emergency_close confirmed=true`: original acquisition panic preserved,
  status `Failed`, `process=true job=true`, `kills=(1,0)`; explicit abandonment
  still `process=true job=true`, `kills=(1,0)` (guard lost lease).
- `emergency_close confirmed=false`: `caught="secondary process close"`
  (original published panic replaced), status `Failed`, `process=true
  job=true`, `kills=(0,0)`; abandonment left `process=true job=false`.
- `revalidate`: `Rejected { code: 6 }` then `IdentityLost { code: 6 }`,
  `owned=false open=true` (actual open handle erased).
Other C1-E1 probes (`early`, `panic_unresolved`, `reclaim`, `lost`, `proof`,
`close_error`, `empty`, `reduced_rights`, `terminal_panic`, `published_panic`,
`double_panic`) retained their prior observations.

## A. Ownership-transition audit (baseline 335c633, before edits)

| # | Transition | Owner before | Owner after success | Owner after failure/unwind |
|---|---|---|---|---|
| 1 | Supplied standard handles | caller `WindowsChildStdio` (`OwnedHandle` x2) | moved into `PrelaunchSetup` at `execute_process` entry | `PrelaunchSetup::finish(self)` consumes setup; rejected close leaves raw fields inside the consumed value which is then dropped without an accountable owner (leak); Drop ignores/passes through panics |
| 2 | Prelaunch setup | `PrelaunchSetup` owns `stdio` and optional `job` | `take_armed_setup` moves both into `WindowsLease` | `finish(self)` consumes ownership to return a diagnostic; Drop ignores error; disposal panic escapes during unwind (`prearm_double` abort); no durable residual owner |
| 3 | Registry admission | `PrelaunchSetup` owns supplied stdio; job not yet created | `PreCreationOwnership` owns reservation + deposit + empty lease, but setup still separately owns stdio/job once created | Admission refusal returns diagnostic only; no reservation exists so residual setup is leaked/erased. Existing reservation: `pre.cancel_no_spawn()` removes entry even when setup disposal failed/residual remains |
| 4 | Job creation & configuration | `create_private_job` local `OwnedHandle` | configured job moved into `PrelaunchSetup` | Config failure calls `job.close()` and discards close result; rejected close loses actual job handle and failure can report Complete |
| 5 | Attribute-list setup | `PrelaunchSetup` + `PreCreationOwnership`; `ProcThreadAttributeList` owns storage | deleted/borrowed list; setup continues | Failure calls `setup.finish()` then `pre.cancel_no_spawn()` regardless of residual disposal |
| 6 | Armed acquisition | `PreCreationOwnership` + `PrelaunchSetup` setup pieces | moved into `AcquisitionGuard`/`WindowsLease` inside `ArmedProcessOutputSlot` | Pre-arming panic: setup Drop unprotected. Pre-acquisition panic: guard Drop cancels reservation (no resources); panicking disposal in guard Drop can abort/lose residual |
| 7 | Confirmed native failure | `AcquisitionGuard` owns lease + reservation + deposit | (not success) — disposal clean cancels reservation | `confirm_failure_and_rollback` takes lease out of guard before `dispose_no_process_setup`; a panic there drops the lease local (inert Drop) and guard cancels reservation; rejected disposal deposits if no panic but lease already moved |
| 8 | Confirmed native success | `AcquisitionGuard` owns lease after infallible output recording | `PublishedProcess` via `into_published`, owning lease/deposit/reservation | Unwind seam calls `handle_confirmed_success_unwind`, which takes lease into a local before catch; post-proof `dispose_settled_handles` is outside the catch, so a disposal panic loses the lease and guard has nothing to deposit |
| 9 | Published ownership | `PublishedProcess` owns lease/deposit/reservation | supervisor borrows lease while published retains it | `supervise` catch -> `emergency_cleanup` catch only wraps cleanup; `finalize_cleanup_attempt` runs outside catch, replacing original payload and leaving deposit to Drop after a secondary unwind |
| 10 | Normal and emergency cleanup | lease borrowed from `PublishedProcess`/guard | `cleanup_windows_lease` returns attempt; disposal/finalization should close post-proof handles | cleanup mutation is in-place, but finalization/disposal is outside protected boundaries in both emergency paths; secondary panic loses or replaces original ownership/payload |
| 11 | Disposal and terminal retention | `WindowsLease` + `OwnedHandle` close state | confirmed close or explicit `ERROR_INVALID_HANDLE` clears field; terminal hook borrows and disposes in place | Rejected revalidation uses boolean `handle_is_valid`; any failed probe (e.g. error 5) is classified `IdentityLost` and clears the raw handle though it is open. Assignment membership branch also derives identity loss from the same boolean. Terminal hook/custody borrowed retention otherwise keeps fields; disposal failure panics to core terminal_retained without retry, but cannot help once B1/B2 lost the lease |

No error diagnostic, raw numeric handle, or empty registry entry is counted as
accountable ownership in the corrective design below.

## Implementation log

- 2026-12-20T19:05+08:00: Implemented B1 continuous setup ownership
  (`PrelaunchSetup` borrows disposal, retains residuals, attaches admitted
  reservation, deposits residuals instead of cancelling, caller-owned
  `WindowsSetupResidual` on no-reservation refusal, job configuration cleanup
  result propagation, borrow-not-take failure disposal).
- Implemented B2 complete protected cleanup/finalization boundary for both
  confirmed-acquisition and published emergency recovery, with in-place lease
  ownership retained in guard/published owner; disposal failure/panic deposits
  residual and preserves original payload.
- Implemented B3 tri-state handle identity probe (`Valid`/`InvalidHandle`/
  `Inconclusive`) for both rejection revalidation and assignment membership
  identity checks; only established invalidity clears ownership.
- Implemented B6 reclaimer startup accounting before spawn (guard drops on
  startup/spawn failure, worker completion last), supervisor/reclaimer fixture
  teardown tracking, unique temp-dir creation via `create_dir` retry, and
  captured job-termination accounting observations in the exactly-once test.
- Added regressions for B1/B2/B3/B6 required evidence; focused Windows suite
  now 59/59 serial and 59/59 default-parallel three consecutive runs.
- 2026-12-20T19:06+08:00: Final native Windows verification at corrective implementation `68ed32f8264df88093a5448adbcad8a74f9b71d3` passed: probes `run.py --parallel` exit 0 (59x3 default parallel, serial 59, custody 20, lib 461 serial, all E1/C1-E1 probes), local default-parallel focused 59x3, serial 59, custody 20, AI lib default 461, SE1 shell 44, all-targets check, diff check. Archived task record and closing commit/push follow.
