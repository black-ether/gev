# fix-windows-resource-ownership — task record

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-20T17:29:48+08:00 (2026-12-20T09:29:48Z)
- Completed: 2026-12-20T18:06:00+08:00

## Report

- Outcome: done. B1, B2, B3 and B6 are corrected and verified on native
  Windows. Normal independently verified launch, containment, assignment,
  resume and process supervision behavior is preserved. No B4/B5 redesign,
  named pipe, overlapped reader, combined supervision, shell transport,
  Session change, host enablement, new dependency or unrelated refactoring
  was added.
- Exact revisions:
  - Baseline: `9f5356da324f454ef80ccf911dd4cd2056f07713`.
  - Evaluated implementation: `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`.
  - Documentation closeout: `79e4c55`.
  - Checkpoint commits on `feat/se2b1b-windows-process-supervision`:
    `94eff41` test isolation;
    `9a2933f` prelaunch setup ownership;
    `4607d98` panic-safe cleanup boundaries;
    `335c6330a10f3e9843a919ec7591065d6e1695d9` final implementation
    (disposal ownership and regressions).
- Baseline reproduction before implementation changes (Codex runner
  `run.py 5dcec3b --parallel`, saved output): `early` reproduced zero close
  attempts, both supplied handles open, live output writer and no registry
  entry for cancel/expired/overflow/relative/cwd/command/env/closed;
  `missing` closed 3 and broke the pipe. `double_panic` exited
  `3221226505` (`0xC0000409`) in the `AcquisitionGuard` destructor.
  `terminal_panic` left the exact handle open and absent from the leased
  field. `close_error` left protected supplied stdout open with unresolved
  cleanup and protected job open after `Complete`/`Reclaimed`.
  `panic_unresolved` retained Failed custody until abandonment, and
  `published_panic` retained process/job but had an unprotected second
  cleanup call. Unmodified default-parallel Windows suite failed 16/33
  (Codex baseline archived failures 12/33 and 15/33), with one test
  consuming another's acquisition panic and global query-failure seam.
- Closure evidence:
  - B6: `test_seams::reset_fixture_state` resets every process-wide switch,
    counter, capture slot, barrier and forced-fault queue; a serialized
    `fixture_guard` holds a process-wide mutex for each interacting fixture
    (preserving supervisor/observer concurrency inside each test); test-only
    `#[cfg(all(test, windows))]` reclaimer accounting waits for previous
    Windows reclaimer threads to exit before resetting the next fixture.
    Added `parallel_fixture_isolation_serializes_interacting_fixtures`.
    Default-parallel unmodified probe run exits 0 and 48/48 repo tests pass
    three consecutive times with no `--test-threads=1` dependency.
  - B1: `PrelaunchSetup` owns supplied standard handles from
    `execute_process` entry through validation/cancellation/expiry/registry
    refusal/setup failures/job creation-configuration/attribute-list
    setup/unwind. The pre-spawn job/stdio guard transfers once into the armed
    lease and is disarmed; all prelaunch returns dispose exactly and report
    non-Complete cleanup if disposal fails. Native creation failure now also
    reports failed cleanup and retains residual setup custody when a close is
    rejected. Regressions cover all reproduced early leaks, setup seam
    failures, pre-arming panic unwind and exact one-time transfer. Corrective
    probe `early`: every no-spawn branch `closes=2 open=[false,false]`
    `output_writer_alive=false`; `missing` `closes=3` and broken pipe.
  - B2: `AcquisitionGuard::drop` no longer initiates process termination,
    waiting, Job Object queries or emergency supervision; its
    `ConfirmedSuccess` path performs only the accountable quarantine deposit;
    proven-idle setup may be disposed. Confirmed-acquisition unwind cleanup is
    run outside the destructor while the guard still owns the lease inside a
    `catch_unwind`; post-publication emergency cleanup is similarly protected
    while `PublishedProcess` retains the actual lease. Secondary cleanup
    panics are caught, residual ownership is deposited, and the original
    panic payload is resumed. Regressions cover unresolved confirmed panic,
    post-publication original-payload preservation, and an isolated-watchdog
    double-panic host-survival case. Corrective probes: `double_panic`
    survives with Failed custody (exit 0; no `0xC0000409`),
    `published_panic` keeps process/job retained as Failed with original
    panic, `panic_unresolved` retains Failed ownership and does one
    termination with no retry/automatic abandonment.
  - B3: `OwnedHandle` disposal now distinguishes confirmed close, rejected
    close with identity still established, genuine identity loss, ambiguous
    close, and interrupted disposal. Fields are refused to be removed before
    success/identity loss; rejected retries revalidate identity; ambiguous or
    interrupted handles are not blindly closed by stale number. Lease/terminal
    disposal mutates fields in place so a panic immediately before native
    close leaves the actual handle in the borrowed lease. Terminal hook
    failure retains the lease through the accepted core panic-retention path.
    Process settlement proof is cached separately from disposal: positive
    termination/query proof is never repeated during disposal recovery.
    Report cleanup status is Complete only when proof and disposal are
    confirmed; protected-handle close failures report Failed/Unresolved and
    explicit abandonment remains `Abandoned`/`resources_not_reclaimed`
    distinct from `Reclaimed`. Regressions cover protected supplied stdio,
    protected native job, panic immediately before native close with actual
    residual retained in lease, rejected-close retention then identity-checked
    recovery, abandonment without false reclamation, native creation failure
    with protected setup, and disposal recovery after positive process proof
    with no repeated termination. Corrective probes: `close_error` both cases
    report `Failed(CleanupFailure { phase: Unresolved, ... })` with handles
    still open after disposition (no false `Complete`/`Reclaimed`);
    `terminal_panic` reports edge handle open and retained in lease with job
    still owned; `quota`, `restrictive`, `trees`, `codes_and_inheritance`,
    `final_gate`, `reclaim`, `lost`, `proof` and `reduced_rights` all pass.
- Resource ownership and disposal rationale:
  - Ordinary disposable handles carry `OwnedHandle` close-state; settlement
    handles (`process`, `job`) have no ordinary destructive destructor and
    are only closed after positive settlement proof or explicit terminal
    transition. `WindowsLease` Drop remains inert.
  - A pre-spawn setup guard is narrowly scoped to proven-idle job/stdio
    before arming/creation; it is disarmed on transfer into the armed lease
    and never destructively owns an unresolved process or assigned Job.
  - Disposal outcomes preserve the actual raw handle until close success or
    genuine identity loss is established. An interrupted/ambiguous state
    stays in the lease and blocks blind retry; rejected closes retain identity
    and may be retried only after revalidation.
  - In production `execute_process`, post-proof disposal runs before cleanup
    status/custody observation is published; settlement proof (`process_proved`)
    remains cached on the lease so reclaimer/abandonment disposal recovery
    closes only residual handles and never repeats termination or Job queries.
    Direct settlement probes still observe the lease's settlement handles
    open after `cleanup_windows_lease`, matching the verified supervision
    boundary.
  - Shared custody was not redesigned. `custody.rs` only gained
    `#[cfg(all(test, windows))]` reclaimer-thread accounting for fixture
    isolation; no Unix-compiled code or shared runtime contract changed.
- Native Windows verification at `335c633` (default execution unless noted):
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows --offline`
    three consecutive runs: **48 passed / 0 failed** each time.
  - Same focused suite serial (`-- --test-threads=1`): **48 passed / 0 failed**.
  - Neutral custody (`--lib custody::tests`): **20 passed / 0 failed**.
  - AI library (`--lib`): **450 passed / 0 failed**.
  - SE1 shell (`--test se1_shell`): **44 passed / 0 failed** (same
    pre-existing unused-`must_use` warnings in that test target).
  - `cargo check --manifest-path ai/Cargo.toml --all-targets --offline`:
    passed (same pre-existing `se1_shell` warnings only).
  - `git diff --check`: clean.
  - Independent Codex probes against `335c633` with `--parallel`: all probe
    cases pass and unmodified default-parallel suite exits 0; key lines are
    recorded above (`early` closes 2/3, `close_error` both Failed Unresolved,
    `terminal_panic` retained in lease true, `double_panic` survived true,
    `published_panic` Failed retained true, normal trees/quota/reclaim/lost/
    proof/reduced_rights unchanged).
  - No WSL Unix regression run was required: the only `custody.rs` edit is
    Windows-test-only `cfg` accounting; Unix-compiled shared custody and
    runtime behavior are unchanged. No full CI dispatch was required for this
    Windows-private correction.
- Left over / remaining obligations:
  - B4 (unassigned leader evidence): live count omits unconfirmed leader;
    missing exit-code retrieval discarded by success path; independent valid
    process identity ignored on lost-job path. Separate corrective assignment.
  - B5 (custody observation/attempt totals): empty unproved lease observation
    can report Reclaimed; missing-lease fallback; Windows entry points do not
    call `begin_cleanup_attempt`, so cumulative attempts remain understated.
    Separate corrective assignment.
  - No named pipes, overlapped reader, combined supervision, shell transport,
    Session changes or host enablement (out of scope, later slices).
  - No CI dispatch or merge; branch is committed and pushed unmerged for
    focused independent evaluation.
- Exact archive path:
  `tasks/archive/fix-windows-resource-ownership-1220-1729.md`.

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

- [x] Verify required references and independent artifacts availability.
- [x] Reproduce B1/B2/B3/B6 baseline evidence before implementation changes.
- [x] B6: isolate/serialize interacting Windows test fixtures; verify parallel isolation.
- [x] B1: accountable prelaunch setup ownership for all exits/unwinds; exact transfer to armed lease.
- [x] B2: remove active supervision from destructors; panic-safe cleanup preserving payload/custody.
- [x] B3: preserve ownership across disposal failure with distinct close/identity/ambiguous outcomes.
- [x] Add focused regressions 1–12 with native handles and deterministic fault seams.
- [x] Native Windows verification: parallel x3, serial, custody, AI lib, SE1 shell, all-targets, diff check.
- [x] Rerun independent Codex probes against corrective revision.
- [x] If shared custody changed, run affected Unix regressions on native WSL ext4. (No Unix-compiled/shared runtime change; only Windows-test-only cfg reclaimer accounting.)
- [x] Checkpoint commits (isolation, prelaunch ownership, panic-safe cleanup, disposal/regressions), archive task record, commit/push unmerged.

## Log

- 2026-12-20T17:29:48+08:00: Created task record before repository inspection.
- 2026-12-20T17:31+08:00: Verified required references/artifacts; reproduced baseline B1/B2/B3/B6 with Codex probes at `5dcec3b` and recorded baseline evidence.
- 2026-12-20T17:36+08:00: Implemented B6 fixture serialization/reset and focused isolation regression; windows parallel suite 34/34.
- 2026-12-20T17:43+08:00: Implemented B1 prelaunch setup ownership/transfer/disposal and regressions; windows parallel suite 37/37.
- 2026-12-20T17:51+08:00: Implemented B2 deposit-only destructor, protected confirmed/post-publication cleanup, original panic preservation, isolated watchdog; windows parallel suite 41/41.
- 2026-12-20T18:00+08:00: Implemented B3 close-outcome and disposal ownership model, separation of settlement proof from disposal, terminal residual retention, and all focused regressions; windows parallel suite 48/48.
- 2026-12-20T18:04+08:00: Final native Windows verification passed (parallel x3 48/48, serial 48/48, custody 20/20, AI lib 450/450, SE1 shell 44/44, all-targets check, diff check); corrective Codex probes all pass at `335c633`.
- 2026-12-20T18:06+08:00: Archived task record, closing documentation commit and unmerged push follow.
