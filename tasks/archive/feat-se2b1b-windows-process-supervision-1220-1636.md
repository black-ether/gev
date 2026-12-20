# feat: Windows process supervision (SE2b.1b)

- Agent: Pi
- Started: 2026-12-20 16:36:24 +0800
- Completed: 2026-12-20 16:59:41 +0800

## Report

- Outcome: done. Native Windows process creation, containment, supervision,
  cancellation/deadline handling and process/job termination proof are
  implemented and verified on native Windows. No named-pipe, overlapped-reader,
  combined-supervision, shell-transport, Session or host-enablement work was
  added. Committed and pushed unmerged for independent evaluation.
- Baseline and implementation SHAs:
  - Exact baseline `shell-execution` HEAD before branch creation:
    `9f5356da324f454ef80ccf911dd4cd2056f07713`.
  - Verified ancestors before editing: accepted SE2b.1a implementation
    `d9fe1727c76ce0f04e51d82db61814909f89ddd5`, documentation closeout
    `9f5356d`, and accepted shared custody implementation
    `aa942bac220763c241094c499c28b3982f082285`.
  - Branch: `feat/se2b1b-windows-process-supervision`.
  - Implementation revision:
    `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec` (`feat: add SE2b.1b
    Windows process supervision`). The archive closeout commit is
    documentation-only after this implementation revision.
- What changed:
  - `ai/src/exec/windows.rs`: extended the SE2b.1a ownership foundation with
    native process specification/validation, private Job Object creation
    (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, no breakaway flags), validated
    aligned `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` storage, suspended
    `CreateProcessW` through the single armed acquisition operation, explicit
    assignment/resume state, bounded supervision, unified cleanup/settlement
    proof, and native deterministic tests with a dedicated helper executable.
  - `ai/Cargo.toml`: enabled the existing pinned `windows-sys` features
    `Win32_System_JobObjects` (process containment) and `Win32_System_Pipes`
    (test-only anonymous `CreatePipe` standard handles). No new crate or
    dependency, no named-pipe implementation and no shared custody change.
- Process and assignment/resume state model:
  - `AssignmentState`: `NotAttempted`, `AttemptedUnknown`, `Confirmed`,
    `Failed` (with saved assignment error). Assignment success/failure is
    recorded immediately; non-`Confirmed` never resumes.
  - `ResumeState`: `NotAttempted`, `EnteredAmbiguous` (set before the call),
    `Released` (return 1), `AlreadyUnsuspended` (return 0),
    `StillSuspended(u32)` (2..=`DWORD_MAX-1`), or `Failed(u32)` (`DWORD_MAX`
    with immediately saved error). `classify_resume_thread` covers all four
    reviewed return classes. Only `Released` may continue supervision; the
    other outcomes report `Uncertain`, never proven non-execution. No loop.
  - Exit is detected only through exact process-handle signalling
    (`WaitForSingleObject`). `GetExitCodeProcess` is not used as an active
    test; native `u32` bits are preserved as `i32` (tested with 259 and
    `0xDEADBEEF`).
- Cancellation, deadline and final pre-resume boundary:
  - Absolute monotonic deadline is established before preparation. Checks are
    cancellation then expiry before launch, after creation, after assignment,
    and again at the final pre-resume decision.
  - Final boundary is the cancellation/expiry check immediately before
    entering `ResumeThread` (only the infallible `EnteredAmbiguous` state write
    precedes the syscall). A cancellation arriving between that check and the
    syscall can still allow execution; shutdown/admission closure cannot cancel
    an already in-flight system call. After release, observed natural leader
    exit wins over cancellation, which wins over deadline expiry; the winning
    cause is frozen before cleanup and cleanup exit codes never alter it.
  - Policy bounds pinned: 10 ms supervisor poll slice and 500 ms termination
    settlement; no hard wall-time guarantee is claimed for native kernel
    calls or scheduling.
- Acquisition-boundary verification:
  - `ArmedProcessOutputSlot::acquire_process` closure contains only the raw
    `CreateProcessW(...) != 0` call and returns its `BOOL`; no logging,
    allocation, assertion, error conversion, callback or test hook intervenes.
  - Private job and two child standard handles are already moved into the
    accountable lease before acquisition. On success the process/thread handles
    are copied and recorded by infallible field writes immediately; failure
    reads `GetLastError` only after the closure returns `false`, ignores
    undefined outputs, and explicitly disposes setup handles. Existing SE2b.1a
    acquisition/unwind/own-regression tests remain green.
  - Confirmed-success unwind runs unified bounded cleanup while the child is
    suspended and unassigned, then either settles truthfully through the
    reservation or deposits unresolved ownership in quarantine. Published-path
    panics run emergency cleanup before resuming the original panic.
- Native termination proof:
  - `cleanup_windows_lease` is the single sequence used by supervisor,
    confirmed-success unwind, reclaimer and abandonment. It closes temporary
    child/thread copies, resolves `AttemptedUnknown` membership via
    `IsProcessInJob`, observes the exact leader handle, terminates the owned
    private Job Object when needed (including descendants after natural leader
    exit and nested jobs) or the exact unassigned/failed-assignment leader
    handle, and requires a fresh successful `JobObjectBasicAccountingInformation`
    query reporting `ActiveProcesses == 0` after leader signalling, with no
    outstanding assignment and no contradictory evidence.
  - Transient query failure records unknown counts but still terminates through
    the known valid job handle and rechecks proof. Genuine handle loss
    (`ERROR_INVALID_HANDLE`) stops operations on that handle, forgets it without
    a stale numeric `CloseHandle`, preserves independent valid handles, reports
    `OwnershipLost`, and never retargets a PID, terminates an ambient job or
    uses `taskkill`.
  - Proof is cached (`process_settled`/`process_proved`), so positive settlement
    is never followed by repeated process cleanup. The 1b supervisor retains no
    additional descendant process handles; independently test-retained handles
    are outside lease proof and verified with bounded watchdogs. Zero active
    job members is claimed only as owned-job emptiness, not universal
    signalling of every historical descendant handle.
- Ownership and disposal audit:
  - `WindowsLease` now owns the private Job Object, settlement-required process
    handle, disposable thread handle, temporary child standard-handle parent
    copies and assignment/resume/leader/proof state. Its `Drop` remains inert.
  - `OwnedHandle`/`SettlementHandle` inert-Drop paths were audited: every
    pre-spawn setup/error/error-unwind path now explicitly closes disposable
    handles or moves them into the accountable lease before acquisition; only
    initialized attribute lists are deleted; lost handles are forgotten without
    closing; terminal release closes each valid handle once and never repeated
    cleanup after proof. Truthful quarantine remains in place for residual
    ownership in 1b; no automatic abandonment was introduced.
- Native regression evidence (native Windows, existing Cargo cache):
  - New/existing Windows process and ownership tests
    (`cargo test --manifest-path ai/Cargo.toml --lib exec::windows --offline --
    --test-threads=1`): **33 passed / 0 failed** (14 existing ownership tests +
    19 supervision/ownership tests, including the isolated restrictive-parent
    helper body); repeated 3 consecutive runs, all **33/0**.
  - Neutral custody contract tests (`--lib custody::tests --
    --test-threads=1`): **20 passed / 0 failed**.
  - AI library (`--lib -- --test-threads=1`): **435 passed / 0 failed**.
  - SE1 shell regressions (`--test se1_shell -- --test-threads=1`):
    **44 passed / 0 failed** (same pre-existing unrelated `unused_must_use`
    warnings in that test target).
  - AI all-targets compilation (`cargo check --manifest-path ai/Cargo.toml
    --all-targets --offline`): passed (same pre-existing test warnings).
  - `git diff --check`: clean (exit 0).
  - Shared custody code was not modified, so affected Unix regressions were not
    required by scope and no WSL run was performed.
- Native test coverage mapping: normal exit; normal leader exit with
  surviving descendant (membership/liveness checked before trigger, return
  active-zero distinguished from independently retained handle signalling);
  explicit cancellation; timeout; nested Job Object; restricted parent job
  native refusal plus deterministic assignment-failure seam; cancellation
  after creation before assignment; cancellation after assignment and at final
  pre-resume check; ambiguous assignment and all ambiguous resume classes;
  exit codes 259 and high-bit; restricted two-handle inheritance and parent
  child-handle closure; external leader termination; transient query failure
  and genuine ownership-loss seams; panic after confirmed acquisition with
  emergency cleanup; unresolved ownership retained through custody/reclaimer;
  exactly-once disposal with repeated abandonment no-op.
- Limitations and remaining obligations:
  - No named-pipe, overlapped reader, combined process/reader supervision,
    production shell argument encoding/transport, Session changes or host
    enablement (out of scope; later slices 1c/1d/1e).
  - On the probed modern Windows host, a restrictive parent job with an
    occupied active-process limit caused native `CreateProcessW` refusal
    (Win32 1816); nested assignment itself succeeded under the probed parent
    UI/limit configurations. The native isolated-process test therefore proves
    restrictive-parent fail-closed creation refusal without rigid error/UI
    assumptions, while the assignment-failure state/cleanup path is proven by
    a deterministic fault seam with intact suspension.
  - Automatic residual-resource reclamation and SE2b-R1 terminal-retention
    resource accounting remain SE2b.1e work; truthful quarantine is retained.
  - The reverse-inheritance host gate remains a host-enablement prerequisite;
    the restricted handle list protects this child only, and test conditions
    do not claim production host inheritance safety.
  - No focused Windows CI scope exists and no CI run was dispatched. Full
    cross-platform CI remains mandatory at SE2b.1e, including verification of
    the shared change introduced by SE2b.1a-C1.
- Exact archive path:
  `tasks/archive/feat-se2b1b-windows-process-supervision-1220-1636.md`.

## Original prompt

# SE2b.1b — Native Windows Process Supervision

## Objective

Implement native Windows process creation, containment, supervision and termination proof using the accepted SE2b.1a ownership foundation.

This milestone concerns process ownership only. Use controlled native helper executables and test-only standard handles.

Do not implement the overlapped reader, production shell transport or combined supervision.

## Repository and baseline

- Repository: `C:\Users\ncode\scripts\gev`
- Base branch: `shell-execution`
- Accepted SE2b.1a implementation: `d9fe1727c76ce0f04e51d82db61814909f89ddd5`
- Documentation closeout: `9f5356d`
- Accepted shared custody implementation: `aa942bac220763c241094c499c28b3982f082285`

Verify these revisions are ancestors of the consolidated baseline.

Record exact baseline HEAD and create branch `feat/se2b1b-windows-process-supervision`.

## Required references

- `docs/SE2B1-IMPLEMENTATION-SPEC.md`
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `docs/SE2B1-DESIGN-Pi.md`
- `C:\Users\ncode\Downloads\SE0-FINAL-AMENDED-SPECIFICATION.md`
- `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md`
- `tasks/archive/feat-se2b1a-windows-ownership-1220-1520.md`
- "C:\Users\ncode\Downloads\SE2B1A-C1-E1-EVALUATION-HANA.md"

The implementation specification and Codex's reviewed amendments govern conflicting original design recommendations.

## A. Native process creation

Implement:

- Private unnamed, non-inheritable Job Object.
- Kill-on-job-close.
- No breakaway flags.
- Suspended CreateProcessW.
- Explicit executable, absolute working directory and Unicode environment.
- STARTUPINFOEXW with explicit restricted handle inheritance.
- Job assignment before resume.

Use controlled test-only standard handles. Do not implement production shell argument encoding or named-pipe transport.

Validate attribute-list alignment, storage lifetime and all native API results.

No unrestricted fallback after assignment failure.

### Mandatory acquisition boundary

Use the accepted ArmedProcessOutputSlot::acquire_process mechanism.

The acquisition closure must contain only the raw CreateProcessW invocation and return its BOOL.

No logging, allocation, assertion, error conversion, callback or other potentially unwinding operation between native success and ownership recording.

Reserve custody and dispatch identity before process creation.

Every actual spawned process, including test helpers launched through the supervisor, must have accountable ownership.

## B. Assignment and resume state

Represent assignment independently from resume.

Distinguish:

- Assignment not attempted.
- Assignment attempted, outcome unknown.
- Assignment confirmed.
- Assignment failed.

Never resume following failed or ambiguous assignment.

Implement the ResumeThread return-value classification from the reviewed specification.

Ambiguous resume outcomes must not be reported as proven never-executed.

Preserve native exit-code bit patterns, including 259 and high-bit values.

Determine process exit through exact handle signalling, not exit-code comparison alone.

## C. Cancellation and deadlines

Establish the absolute deadline before preparation.

Check cancellation and expiry:

- Before launch.
- After process creation.
- After assignment.
- Immediately before resume.

Observed cancellation prevents further launch or resume.

Document the final pre-resume decision boundary and its unavoidable race.

After resume, apply the reviewed observation precedence:

1. Observed natural leader exit.
2. Cancellation.
3. Deadline expiry.

Freeze the winning terminal reason.

Use bounded observation and process settlement budgets from the implementation specification.

Do not claim a hard wall-time guarantee for native kernel calls.

## D. Process termination and settlement

Terminate the owned private Job Object when required, including cleanup of descendants after natural leader exit.

Confirmed process settlement requires:

- Exact leader process handle signalled.
- Fresh zero active-process count in the owned Job Object.
- No outstanding assignment or contradictory membership evidence.
- Settlement of additional verified process handles actually retained.

This establishes process settlement only. Full execution cleanup will additionally require reader and owned-resource settlement in later milestones.

Do not claim every historical descendant handle is already signalled merely because ActiveProcesses is zero.

Handle:

- Assignment failure with intact suspension.
- Assignment outcome unknown.
- Nested jobs.
- Restrictive parent jobs.
- External termination.
- Query failure.
- Partial settlement.
- Genuine ownership loss.

Never retarget a PID or terminate an ambient Job Object.

No taskkill fallback.

No repeated process cleanup after positive settlement proof.

## E. Ownership and disposal

Extend the accepted WindowsLease only as necessary for process supervision.

Ensure all process, thread, Job Object and temporary setup handles have accountable ownership.

Audit ordinary OwnedHandle acquisition paths so that inert Drop does not silently leak disposable resources during errors or unwinding.

Use explicit disposal or accountable retention.

Preserve actual unresolved process ownership through the existing custody mechanism.

The full combined process/reader backend and automatic residual-resource reclamation remain SE2b.1e work. For this slice, truthful quarantine is acceptable where automatic reclamation is not yet implemented.

Do not publish confirmed cleanup without proof.

Do not introduce automatic abandonment.

## F. Handle inheritance

Use only explicitly intended child standard handles.

Keep process, thread, Job Object and unrelated handles non-inheritable.

Close parent copies of child-only handles at the appropriate pre-resume boundary.

Preserve the reverse-inheritance host gate.

A restricted handle list protects this child from unintended inheritance; it does not prevent another unrestricted launcher from inheriting temporarily inheritable handles.

Use controlled test conditions. Do not claim production host inheritance safety.

## G. Native Windows tests

Use dedicated helper processes, readiness synchronization, exact retained process handles and bounded independent watchdogs.

Cover:

1. Normal process exit.
2. Normal leader exit with surviving descendants.
3. Explicit cancellation.
4. Timeout.
5. Nested Job Objects.
6. Restrictive parent Job Object and assignment failure.
7. Cancellation after creation and before assignment.
8. Cancellation after assignment and before resume.
9. Ambiguous assignment/resume fault seams.
10. Exit codes 259 and high-bit values.
11. Restricted handle inheritance.
12. External process termination.
13. Query failure and genuine ownership-loss seams.
14. Panic after confirmed process acquisition.
15. Unresolved process ownership retained through custody.
16. Exactly-once disposal of safely settled resources.

Verify descendant membership and liveness before triggering cleanup.

Distinguish zero active members at supervisor return from eventual signalling of independently retained descendant handles.

Use actual Windows kernel behaviour wherever possible. Deterministic seams supplement native evidence for rare failure paths.

Do not run the final 50–100 mixed process/reader resource-stability experiment yet. That belongs to SE2b.1e.

## H. Verification

Run on native Windows:

- New process supervision tests.
- Existing Windows ownership tests.
- Neutral custody tests.
- AI library tests.
- SE1 shell regressions.
- AI all-targets compilation check.
- git diff --check.

If shared custody code changes, run affected Unix regressions using native WSL ext4.

No focused Windows CI scope currently exists. Record this limitation.

Full cross-platform CI remains mandatory at SE2b.1e, including verification of the shared change introduced by SE2b.1a-C1.

## Deliverables

Archive an implementation task record containing:

- Exact baseline and implementation SHAs.
- Process and assignment/resume state model.
- Acquisition-boundary verification.
- Native termination proof.
- Ownership and disposal audit.
- Native regression evidence.
- Known limitations and remaining obligations.
- Exact archive path.

Commit and push unmerged for independent Codex evaluation.

## Scope restrictions

- No named-pipe implementation.
- No overlapped reader.
- No production output collector or drain integration.
- No combined process/reader supervision.
- No production shell transport.
- No Session changes.
- No host enablement.
- No unrelated refactoring.
- No new dependencies without explicit approval.

Stop after process supervision is implemented and verified.

## Requirements checklist

- [x] Verify baseline ancestry and record exact baseline HEAD; create branch `feat/se2b1b-windows-process-supervision`.
- [x] Native suspended process creation with private kill-on-close Job Object, restricted inheritance, Unicode environment, and atomic acquisition boundary.
- [x] Separate assignment/resume state and classification; preserve native exit-code bits and use handle signalling.
- [x] Cancellation/deadline checks, final pre-resume boundary, and post-resume precedence.
- [x] Job termination, confirmed settlement, failure handling, and exact-once cleanup.
- [x] Accountable ownership/disposal audit and truthful custody retention.
- [x] Handle inheritance constraints and reverse-inheritance host gate preserved.
- [x] Cover all 16 native Windows test scenarios and verify descendant membership/liveness.
- [x] Run required native Windows verification, git diff --check, and Unix regressions if shared custody changes.
- [x] Archive task record with required deliverables, commit, and push unmerged.

## Log

- 2026-12-20 16:36:24 +0800: Created task record before any repository inspection or implementation.
- 2026-12-20 16:59 +0800: Verified baseline ancestry and created branch; implemented native process supervision and tests; native Windows verification passed (33 windows, 20 custody, 435 lib, 44 se1_shell, all-targets check, diff check); implementation committed as `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec`; archiving task record and pushing unmerged.
