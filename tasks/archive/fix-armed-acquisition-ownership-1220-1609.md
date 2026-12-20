# SE2b.1a-C1 — Armed Acquisition Ownership Correction

## Report

- Outcome: done (B1 corrected, native Windows and affected native WSL
  ext4 regressions verified, committed and pushed unmerged for focused
  independent evaluation; no full CI dispatch was required because the
  correction is Windows-foundation-private apart from one narrow
  reservation failure-publication method).
- Baseline reproduction (evaluated implementation
  `2a7ae1d05b39e15cee12a0e8f8530f0492c62485`):
  - The existing test
    `panic_before_publication_rolls_back_without_closing_outputs`
    passed at baseline while asserting the defective B1 outcome: after
    simulated successful acquisition (real open event handles written
    into the armed output slot) and unwinding at the pre-publication
    seam, the dispatch entry was removed, `outstanding()` was empty,
    both actual handles stayed open, and no close was attempted; the
    handles were orphaned with no accountable owner.
  - A temporary corrected-expectation probe,
    `b1_baseline_probe_unwind_after_simulated_acquisition_retains_entry`,
    was added to the Windows tests against the unmodified
    implementation and failed at `dispatch lookup must survive unwind
    after acquisition attempt`. The probe was removed and replaced by
    the corrected regressions below.
- Corrective implementation SHA:
  `d9fe1727c76ce0f04e51d82db61814909f89ddd5` (`fix: retain armed
  acquisition ownership across Windows unwinds`). The task-record
  archive closeout is documentation-only after this implementation
  revision.
- What changed:
  - `ai/src/exec/windows.rs`:
    - Added explicit `AcquisitionState`:
      `NotAttempted`, `AttemptedUnknown`, `ConfirmedFailure`,
      `ConfirmedSuccess`, `Published`.
    - Added `AcquisitionGuard` with state-dependent `Drop`:
      - `NotAttempted`/`ConfirmedFailure`: explicit reservation rollback
        as no-spawn; no handle ownership fabricated.
      - `AttemptedUnknown`: marks the reservation post-fork before the
        acquisition call and on unwind publishes terminal `Failed` via
        `CustodyReservation::fail_unwound_without_lease` with an explicit
        "acquisition outcome unknown ... API output fields not
        interpreted" error; undefined outputs are never adopted, closed
        or treated as handles.
      - `ConfirmedSuccess`: actual process/thread handles are recorded in
        the lease immediately after API success; every later unwind
        deposits that actual lease through the existing deposit guard
        into registry quarantine as `Failed`, never rolling back or
        closing.
      - `Published`: ownership has moved into `PublishedProcess`, whose
        existing unwind deposit path applies.
    - Replaced the separate `output_storage`/`publish_success` seam with
      one protected `ArmedProcessOutputSlot::acquire_process` operation.
      The attempt is marked before the closure/API call; confirmed
      success copies the actual process/thread handles into the lease in
      an infallible sequence with no test hook or fallible work between
      API success and accountable ownership; confirmed failure ignores
      undefined outputs and explicitly rolls back as no-spawn. Test
      seams now fire before the acquisition attempt or only after
      confirmed success has already been recorded, never between API
      success and ownership recording.
  - `ai/src/exec/custody.rs`: added narrow
    `CustodyReservation::fail_unwound_without_lease(&str)` to publish a
    truthful terminal `Failed` retaining the entry and dispatch lookup
    without inventing/adopting a lease, leaving explicit recorded
    abandonment as the only barrier release. No registry redesign.
  - `ai/src/exec/windows.rs` tests: replaced the incorrect rollback
    expectation and added regressions covering: panic before arming;
    panic after arming but before acquisition; explicit acquisition
    failure with undefined output fields containing real open handles;
    unknown acquisition outcome; panic after confirmed successful
    acquisition before publication (B1 regression); panic after
    publication; dispatch lookup and outstanding custody after unwind;
    actual acquired handles retained in quarantine until abandonment;
    and repeated recorded abandonment with exactly-once handle
    disposal (one `CloseHandle` per actual handle).
- Acquisition-state and ownership rationale:
  - The boundary between "no acquisition attempted/confirmed failure"
    and "a creation call may have run" is marked irreversibly just
    before calling the acquisition closure. Only states strictly before
    that boundary can implicitly remove the reservation as no-spawn.
  - Confirmed API success immediately records the actual handles in the
    lease; the guard retains them across any subsequent unwind and
    deposits the actual lease into quarantine. Registry failure reports
    remain outstanding and observable by dispatch lookup without a
    custody token reaching the caller.
  - Output storage is never interpreted based on nonzero field values:
    failure and unknown outcomes leave raw outputs untouched; only the
    explicit success boolean returned by the acquisition call causes
    handle adoption. No hidden destructive Drop cleanup, automatic
    abandonment, or empty-entry substitution is used.
- Regression evidence (native Windows, existing Cargo cache):
  - Windows ownership tests
    (`cargo test --manifest-path ai/Cargo.toml --lib exec::windows --
    --test-threads=1`): **14 passed / 0 failed**.
  - Neutral custody contract tests (`--lib custody::tests --
    --test-threads=1`): **20 passed / 0 failed**.
  - AI library (`--lib -- --test-threads=1`): **416 passed / 0 failed**.
  - SE1 shell regressions (`--test se1_shell -- --test-threads=1`):
    **44 passed / 0 failed**.
  - AI all-targets compilation (`cargo check --manifest-path
    ai/Cargo.toml --all-targets`): passed (same pre-existing unrelated
    `unused_must_use` warnings in `tests/se1_shell.rs`).
  - `git diff --check`: clean.
  - Affected Unix regressions at implementation revision `d9fe172` on
    native WSL ext4 `/home/blacketherjojo/src/gev` (existing cache;
    proxies unset):
    - `cargo test --manifest-path ai/Cargo.toml --all-targets --
      --test-threads=1`: passed (no failures).
    - Focused counts confirmed: `custody::tests` **20 passed**;
      `--lib` **434 passed**; `se1_shell` **44 passed**;
      `se2a3_unix` **51 passed**; `se2h2_unix` **7 passed**; all 0
      failed.
- Remaining limitations:
  - No `CreateProcessW` implementation, Job Object supervision, named
    pipes, overlapped I/O, host enablement, new dependency or unrelated
    refactoring was added.
  - The acquisition closure passed to `acquire_process` must only invoke
    the raw acquisition API and return its success result; later 1b
    integration must not insert fallible/test work between the API call
    and returning that boolean (the method itself records ownership
    immediately on return).
  - An unknown acquisition outcome establishes no handle ownership by
    design because API output fields are undefined; its retained
    `Failed` entry records that explicitly, and explicit abandonment
    records `Abandoned`/`resources_not_reclaimed` without closing those
    unadopted fields.
  - No CI run was dispatched; the correction stays Windows-private plus
    one narrow shared reservation method whose affected Unix regressions
    passed locally. Independent focused evaluation remains pending.
- Exact archive path:
  `tasks/archive/fix-armed-acquisition-ownership-1220-1609.md`.

## Task record

- Agent: DeepSeek-V4.1-Flash-1214 (pi via moyu)
- Started: 2026-12-20 16:09:32 +0800
- Completed: 2026-12-20 16:21:05 +0800

## Original prompt

# SE2b.1a-C1 — Armed Acquisition Ownership Correction

## Objective

Close B1 from Hana's SE2b.1a-E1 evaluation.

Preserve the accepted specification, native handle primitives and shared custody architecture.

## Repository and revisions

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2b1a-windows-ownership`
- Baseline: `07dfa6cf65b281ef5223e79cd3a82c670ed9f6d5`
- Evaluated implementation: `2a7ae1d05b39e15cee12a0e8f8530f0492c62485`
- Documentation closeout: `2dda38b`

Continue on the existing branch.

## Required references

- "C:\Users\ncode\Downloads\SE2B1A-E1-EVALUATION-HANA.md"
- `docs/SE2B1-IMPLEMENTATION-SPEC.md`, particularly §1.1.
- `docs/SE2B1-DESIGN-EVALUATION-CODEX.md`
- `tasks/archive/feat-se2b1a-windows-ownership-1220-1520.md`
- `tasks/archive/fix-backend-hook-panic-safety-1220-1236.md`

## A. Reproduce B1

Inspect the existing regression:

`panic_before_publication_rolls_back_without_closing_outputs`

Establish that unwinding after simulated successful acquisition currently:

- Removes the registry reservation.
- Removes dispatch lookup.
- Leaves actual native handles open.
- Loses accountable resource ownership.

Record the baseline evidence.

Replace the incorrect regression expectation.

## B. Correct armed acquisition ownership

Establish an explicit acquisition-state boundary that distinguishes:

- Acquisition not attempted.
- Acquisition attempted, outcome unknown.
- Confirmed acquisition failure.
- Confirmed acquisition success.
- Published ownership.

Required invariants:

- Once acquisition may have occurred, implicit unwinding cannot remove the custody record as no-spawn.
- Confirmed successful acquisition must retain the actual handles across every subsequent unwind.
- Dispatch lookup remains available even when no custody token reaches the caller.
- Explicit confirmed no-spawn failure permits rollback.
- Undefined API failure outputs are never adopted, closed or treated as valid handles.
- Panic before acquisition does not fabricate resource ownership.
- Unknown acquisition outcomes remain explicitly unknown.
- No hidden destructive cleanup.
- No automatic abandonment.

Prefer encapsulating acquisition and success recording within one protected operation, so the subsequent CreateProcessW integration cannot accidentally insert a fallible operation between successful acquisition and accountable ownership.

Do not merely preserve an empty registry entry while losing the actual acquired handles.

Do not infer acquisition success from nonzero output fields.

Keep this correction private to the Windows ownership foundation wherever possible.

## C. Regression tests

Use real disposable Windows handles and deterministic simulated acquisition seams.

Cover:

1. Panic before arming.
2. Panic after arming but before acquisition.
3. Explicit acquisition failure with undefined output fields.
4. Unknown acquisition outcome.
5. Panic after confirmed successful acquisition but before normal publication.
6. Panic after publication.
7. Dispatch lookup and outstanding custody after unwind.
8. Actual acquired handles retained in quarantine.
9. Explicit recorded abandonment followed by exactly-once handle disposal.

Assert actual ownership, handle validity, close-attempt counts, registry state and truthful reports.

Ensure the regression for B1 fails against the original implementation and passes against the correction.

## D. Verification

Run on native Windows:

- All Windows ownership tests.
- All neutral custody tests.
- AI library tests.
- SE1 shell regressions.
- AI all-targets compilation check.
- `git diff --check`.

If shared custody code changes, run affected Unix regressions using the native WSL ext4 cache.

No full CI dispatch is required if the correction remains Windows-private.

## Deliverables

Archive a corrective task record containing:

- Baseline reproduction.
- Corrective implementation SHA.
- Acquisition-state and ownership rationale.
- Native regression evidence.
- Remaining limitations.
- Exact archive path.

Commit and push unmerged for focused independent evaluation.

## Scope restrictions

- No CreateProcessW implementation.
- No Job Object supervision.
- No named pipes or overlapped I/O.
- No registry redesign.
- No new dependencies.
- No host enablement.
- No unrelated refactoring.

Stop after B1 is corrected and verified.

## Requirements checklist

- [x] Reproduce B1 baseline and record evidence.
- [x] Implement explicit acquisition-state boundary and ownership correction.
- [x] Replace incorrect regression expectation.
- [x] Add regressions covering items 1-9.
- [x] Prove B1 regression fails at baseline and passes after correction.
- [x] Verify native Windows ownership, neutral custody, AI lib, se1_shell, all-targets check, git diff --check.
- [x] Run affected Unix regressions on native WSL ext4 because shared custody code changed.
- [x] Archive task record with required evidence and correct implementation SHA.
- [x] Commit and push unmerged.

## Plan / log

- 2026-12-20 16:09 +0800: Task record created before repository changes.
- 2026-12-20 16:10 +0800: Baseline B1 reproduced at `2a7ae1d`:
  existing rollback test passed while removing the entry and leaving real
  handles open; temporary corrected-expectation probe failed at missing
  dispatch lookup.
- 2026-12-20 16:14 +0800: Implemented explicit acquisition-state guard
  and protected acquisition operation in `ai/src/exec/windows.rs`;
  added narrow `fail_unwound_without_lease` reservation path in
  `ai/src/exec/custody.rs`; replaced/expanded Windows regressions.
- 2026-12-20 16:16 +0800: Native Windows verification passed: 14
  ownership, 20 neutral custody, 416 AI lib, 44 se1_shell,
  all-targets check, `git diff --check`.
- 2026-12-20 16:18 +0800: Committed corrective implementation
  `d9fe1727c76ce0f04e51d82db61814909f89ddd5`.
- 2026-12-20 16:19 +0800: Native WSL ext4 all-targets and focused
  affected Unix regressions passed at `d9fe172` (custody 20, lib 434,
  se1_shell 44, se2a3_unix 51, se2h2_unix 7; 0 failed).
- 2026-12-20 16:21 +0800: Archived task record; closing documentation
  commit and unmerged push follow.
