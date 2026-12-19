# SE2a.2 consolidation — Hana SE2a.2-C2 acceptance

- Agent: Ether
- Started: 2026-12-19 14:02 +0800
- Completed: 2026-12-19 14:12 +0800
- Status: SE2a.2 (Unix shell transport) **independently ACCEPTED by
  Hana (SE2a.2-C2) at implementation
  `7d8bfcc04c8b21602b180e026b14d5795018d15d`**, consolidated into
  `shell-execution` by merge
  `7238b829876db1106707bf3ed4d35914a5b4613d`. Branch tip at
  consolidation: `8e5dae3` (task-record tail only; the accepted
  implementation is `7d8bfcc`, unchanged).

## Report (reused as the final reply)

- Outcome: done — full CI green at the exact accepted revision,
  branch consolidated with history preserved, acceptance and CI
  evidence recorded. No production code changed.
- What changed: merge commit `7238b82` only, plus these records.
  The merged tree is byte-identical to `8e5dae3`
  (`git diff 8e5dae3 HEAD` empty after the merge).
- How: (1) reran only the failed job of full run 50432478984 via
  `gh run rerun --failed` — no new full run dispatched;
  (2) `git merge --no-ff se2a2-unix-shell-transport` into
  `shell-execution` (from `575532d`); no squash, no force-push.
- Verification:
  - Full CI run
    [50432478984](https://github.com/black-ether/gev/actions/runs/50432478984),
    head `7d8bfcc`, attempt 1: 11/12 matrix jobs success. Sole
    failure: `test (windows-latest)`, gev-ai step — three gevcard
    credential-store concurrency tests (see reliability debt
    below); that suite read 376 passed / 3 failed.
  - Attempt 2 (rerun of the failed job only, same head `7d8bfcc`):
    `test (windows-latest)` success → run conclusion **success,
    12/12 matrix jobs green** at the exact accepted revision.
  - Merge tree identity verified as above.
- Left over: the SE2a.3 obligations below (all open), the musl
  limitation and the Windows credential-store reliability debt
  (both recorded, neither fixed — no production changes were
  authorised in this consolidation).

## SE2a.3 obligations (preserved — none closed here)

All mandatory obligations in
`tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
remain open and are carried into SE2a.3 unchanged:

1. Signal inheritance and timeout-domain enforcement (child
   signal-state sanitisation is now implemented by SE2a.2 stage 7;
   the bounded/nonblocking consumer contract and host-side
   enforcement remain the integrating host's obligation).
2. Host-wide descriptor isolation.
3. SIGCHLD and foreign-reaper exclusion.
4. Unresolved-process custody contract.
5. Custody-thread registry, completion reporting, barrier release
   and host-exit policy.
6. Failed cleanup resource identification.
7. Final-drain truncation accounting (collector integration,
   including delivered-vs-dropped surfacing).
8. Hidden second Drop cleanup attempt.

Deferred debt items 9–11 of the same record also stand. The
`GEV_TMP_DIR` child-environment policy decision (recorded in the
SE2a.2 feature and C1 records; the variable still passes into the
child unchanged) likewise remains open for SE2a.3.

## musl portability limitation (recorded at acceptance)

The accepted transport was validated on glibc (Linux) and macOS
libc only. The B3-R reserved-signal skip assumes the Linux/glibc
reserved pair (signals 32/33 with EINVAL on disposition query) and
the B2-R transport limit assumes glibc `sysconf`/`getrlimit`
semantics; both are libc-specific. **musl libc targets are
unverified** — the reserved-signal behaviour and the
`_SC_ARG_MAX` derivation may differ under musl. Recorded as a
portability limitation of the accepted implementation; not fixed
here (no production changes authorised).

## Terminology correction — "2 MiB kernel cap"

Earlier wording (in `ai/src/exec/unix.rs` comments and echoed in
the SE2a.2 records) called the 2 MiB figure "the kernel's 2 MiB
hard cap". That is misleading and is corrected here: Linux has no
fixed 2 MiB kernel hard cap on aggregate argv+environment. The
kernel rule is one quarter of `RLIMIT_STACK`, substituting the
8 MiB `_STK_LIM` default when the stack rlimit is
`RLIM_INFINITY` — which yields 2 MiB under that substitution. The
2 MiB in the transport code is the implementation's own cap on
its derived limit, equal to that substituted value, not an
independent kernel cap. (Production comments are unchanged in
this consolidation per the no-production-changes instruction;
this record is the correction of record.)

## Separate reliability debt — Windows credential store (not SE2a.3)

Intermittent Windows credential-store test failures, recorded as
reliability debt separate from SE2a.2 and from the SE2a.3
obligations: in full run 50432478984 attempt 1, the Windows
gev-ai suite failed exactly three gevcard concurrency tests —
`two_processes_store_disjoint_credentials`,
`verification_holds_under_concurrent_disjoint_writes`,
`two_processes_same_credential_serialize_truthfully` — and the
identical code passed the rerun with no change. This matches the
already-deferred gevcard test-robustness concern
(`tasks/2026-12-14-gevcard-test-robustness.md`). Not an SE2a.2
defect: the accepted transport does not touch the credential
store. No fix attempted here.

## Original prompt (Jojo, 2026-12-19)

SE2a.2-C2 is independently ACCEPTED at `7d8bfcc` by Hana.

1. Rerun only the failed Windows job from workflow run
   `50432478984`, preserving the exact implementation revision.
2. Once full CI is green, consolidate
   `se2a2-unix-shell-transport` at `8e5dae3` into
   `shell-execution`, preserving history.
3. Record independent acceptance, CI evidence and the resulting
   revision.
4. Preserve all mandatory SE2a.3 obligations. Add the recorded
   musl portability limitation and correct the misleading 2 MiB
   kernel-cap terminology in the task record.
5. Record the intermittent Windows credential-store failure as
   separate reliability debt.

No production-code changes, force-pushes, redundant full CI runs
or unrelated corrections. Push the consolidated branch and report
its exact revision.

## Requirements checklist

- [x] Failed Windows job of run 50432478984 rerun only
      (`--failed`), head preserved at `7d8bfcc`; run green 12/12
- [x] `se2a2-unix-shell-transport` @ `8e5dae3` merged into
      `shell-execution` with history preserved (`--no-ff`,
      tree identical to `8e5dae3`)
- [x] Acceptance, CI evidence and resulting revision recorded
- [x] SE2a.3 obligations preserved; musl limitation added;
      2 MiB terminology corrected in the task record
- [x] Windows credential-store failure recorded as separate
      reliability debt
- [x] No production-code changes, no force-push, no redundant
      full CI run; consolidated branch pushed
