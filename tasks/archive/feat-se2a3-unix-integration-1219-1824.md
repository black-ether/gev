# SE2a.3 — Unix execution integration and custody

- Agent: Ether
- Started: 2026-12-19 18:24 +0800
- Completed: 2026-12-19 (implementation; awaiting Hana evaluation)
- Branch: `se2a3-unix-integration-custody` from `shell-execution` at
  `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9` (local and origin verified).
- Governing spec: `SE2A3-IMPLEMENTATION-SPEC.md` (Jojo, 2026-12-19).
  Acceptance checklist: `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
  (obligations 1–8 mandatory, 9–11 deferred debt). Where the spec and
  Ether's design review differ, the spec governs.

## Report (final, at top)

- Outcome: implemented on branch `se2a3-unix-integration-custody`,
  left UNMERGED for Hana's independent evaluation. Implementation
  revisions: `ac85f4e` (contract), `76a96b8` (supervisor + registry),
  `01e231f` (executor + Session barrier), `6febf87` (tests + fixes),
  `e61d456` (CI), `634eea8` (unit-test corrections; final
  implementation revision).
- What changed: foreground Unix execution is integrated through
  `gev_ai::Session` — `UnixShellExecutor` (SE2a.2 transport +
  SE2a.1 supervisor + BoundedCollector + executor-owned custody
  registry with one tracked reclaimer thread), the Session
  custody barrier, final-drain accounting on every result,
  decision-6 environment exclusions, pre-spawn SIGCHLD and
  prepared-env validation, and the §5 preparation helper
  (exposed, unattached). No CLI/editor/daemon/gevh enablement,
  no provider/approval/shell-selection/SE1-budget changes.
- How: stages A–E per the plan below; cleanup mapping corrected
  in the one `cleanup_owned_with_budget`; unresolved leases are
  transferred to the registry without dropping through a
  cleanup destructor; the supervisor never invokes host sink
  code (bounded mailbox, Session forwards on `poll` through the
  existing redaction boundary).
- Verification (local, this VM, Linux): focused targets — lib
  408, se2a1_unix 17, se2a1_unix_probes 5, se2a1_unix_reclamation
  5, se2a2_unix 18, se2a3_unix 22, se1_shell 44, all exit 0; one
  `cargo test --manifest-path ai/Cargo.toml --all-targets`:
  559 passed / 0 failed / 1 ignored, exit 0; `git diff --check`
  clean. Blocked-consumer measurement: cancel-to-outcome
  5.4 ms (measured) while a progress consumer was blocked for
  ~3 s. CI at final revision `634eea8`: unix-dev run
  50479848725, full run 50479851752 — dispatched, status
  queued/in-progress at submission, UNVERIFIED (polling stopped
  per protocol). Superseded first dispatches at `e61d456`
  (50478720404 / 50478735464) were sent before the new unit
  tests were first compiled; that revision's lib *test* target
  does not compile (OsStr argument errors in the new env test)
  — Ether's error, corrected at `634eea8` and re-dispatched.
- Left over: Hana's evaluation; SE3/SE4 host enablement gates
  (below); obligation 11 remains deferred debt.

## Requirements checklist

- [x] Cleanup mapping: counted members / failed enumeration / budget
      exhaustion after KILL settlement ⇒ unresolved (leader unreaped,
      `Failed`); `SurvivorsPossible` only for confirmed-empty group.
- [x] Executor-owned custody registry: bounded capacity + reclaimer
      ensured before fork; lease transfer without Drop cleanup; one
      reclaimer thread; status published before slot release; fairness;
      `shutdown(deadline)` → Drained/Outstanding, admission closes first.
- [x] Contract: custody status per dispatch, outstanding enumeration,
      bounded shutdown, recorded abandonment; mock controllable states;
      no default converting unknown custody to Reclaimed; `Finished`
      wording → settled (debt 9).
- [x] Session barrier: releases only after worker joined + result
      delivered + custody Reclaimed (or recorded Abandoned); `poll()`
      never blocks on cleanup; status/cancel/shutdown usable while held.
- [x] Collector + mailbox: BoundedCollector on the merged pipe;
      supervisor callback only pushes + publishes a coalesced snapshot
      to a bounded mailbox; Session forwards via redaction on `poll()`;
      no per-command forwarder thread; no sink calls on supervisor thread.
- [x] Final drain accounting: handed/discarded-observed/EOF/stop-reason/
      unobserved-remaining; `Complete` only on clean EOF; debt 10 test
      rename + deterministic final-drain panic staging.
- [x] Environment (decision 6): remove GEV_TMP_DIR, BASH_ENV, ENV,
      SHELLOPTS, BASHOPTS, CDPATH, PROMPT_COMMAND, PS4, BASH_XTRACEFD,
      BASH_FUNC_*%% from source and additions via env_names_equal;
      credentials last; observable shell effects tested.
- [x] Pre-spawn: reject ignored SIGCHLD / SA_NOCLDWAIT; validate direct
      prepared env (names/values/duplicates) content-free.
- [x] Preparation helper (§5) exposed unattached; PATH + env checked together.
- [x] Tests: se2a3_unix target; custody/fault/barrier/collector/drain/env
      coverage per spec §6; rename the phase-blind final-drain test.
- [x] CI: unix-dev runs se2a3_unix (Ubuntu + macOS ARM + Intel);
      scope=full once at the final implementation revision.
- [x] Obligations addendum recorded (1–8, 9–11, per-host gates, musl limit).

## Baseline defects demonstrated (regression-first)

- **Members-remaining mislabelled `SurvivorsPossible`** (baseline
  `cleanup_owned_with_budget`): the baseline reaped the leader and
  returned `SurvivorsPossible` while counted group members
  remained, leaving Session's barrier with no owner. Demonstrated
  by code trace at baseline (a live member surviving KILL
  settlement cannot be staged deterministically — SIGKILL is
  uncatchable — so no live staging is claimed); the corrected
  mapping is proven by the failed-enumeration unresolved test and
  the TERM-ignoring-descendant inline-settlement test.
- **Custody invisible after result delivery** (obligations 4/8):
  at baseline `ExecResult` carried no custody token and the
  dropped `OwnedProcess` ran a hidden second cleanup attempt;
  demonstrated by baseline code inspection. Now:
  `ExecResult.custody_id` + registry-owned lease.
- **`GEV_TMP_DIR` reached the child at baseline**: demonstrated —
  SE2a.2's own test asserted the pass-through and FAILED the
  moment decision 6 was applied (stage-B run), proving the
  baseline behaviour before the test was updated to the new
  policy.
- **Final drain silently dropped its remainder** (obligation 7):
  baseline `final_drain` capped delivery with no accounting;
  now every drain produces a `DrainReport` and every executor
  result carries a `StreamCaptureReport`.

## Obligations addendum (docs-se2a-integration-obligations-1218-1508)

The original obligations text is unchanged; this is the SE2a.3
outcome per obligation.

1. Signal inheritance / timeout-domain — RESOLVED for the
   integrated path: child signal sanitisation (SE2a.2 stage 7)
   stands, and consumer time is out of the enforcement domain
   structurally: the supervisor never invokes host sink code
   (mailbox design); measured blocked-consumer (~3 s)
   cancel-to-outcome 5.4 ms.
2. Host-wide descriptor isolation — REMAINS A PER-HOST GATE.
   Executor-internal isolation is retained; host-wide isolation
   is not claimed (module docs say so).
3. SIGCHLD / foreign-reaper exclusion — RESOLVED at executor
   level: pre-spawn refusal of ignored SIGCHLD / SA_NOCLDWAIT
   (helper-process tests), foreign reap ⇒ OwnershipLost with no
   further signalling (tested, member survives). Hosts must
   still not reap executor children — SE3/SE4 gate.
4. Unresolved-process custody contract — RESOLVED: custody
   token on the result + the ShellExecutor custody surface
   (status / outstanding / shutdown / abandon); the registry,
   not the Session, owns the lease.
5. Custody registry / completion / barrier / host-exit —
   RESOLVED in the library: one tracked reclaimer thread,
   terminal status published before slot release, Session
   barrier per decision 1, `shutdown(deadline)` →
   Drained/Outstanding. Abrupt host exit cannot guarantee
   descendant cleanup — SE3/SE4 hosts must call shutdown
   before exit (documented on the API).
6. Failed-cleanup resource identification — RESOLVED in
   structured, PID-free form: `CustodyReport` (phase,
   leader-exit-known, live member count when known, attempts,
   age, last error, resources-not-reclaimed). No PID is used
   as a portable custody key, per spec.
7. Final-drain truncation accounting — RESOLVED: DrainReport
   (handed / discarded-observed / EOF / stop reason /
   unobserved-remaining) + StreamCaptureReport; Complete only
   on clean EOF; Session states incompleteness next to the
   result, distinct from retention truncation.
8. Hidden second Drop attempt — RESOLVED for the registered
   (Session-facing) path: settlement/transfer is explicit
   before the supervisor returns; Drop remains only as a
   panic backstop. The unregistered `execute_process` path
   keeps its documented SE2a.1 backstop semantics.

Deferred debt:
9. `Finished` wording — DONE: renamed `CustodyOutcome::Settled`
   (settled includes failed settlement).
10. Final-drain panic staging — DONE: the phase-blind test is
    renamed `panicking_consumer_keeps_custody_settled` with its
    scope stated; the deterministic drain-entry panic test
    (test_seams hook) is in se2a3_unix.
11. Enumeration / process-identity reliability — REMAINS
    DEFERRED, unchanged (macOS fallback counting, /proc
    hidepid skips, pidfd not adopted).

Platform limits, plainly: supported targets are Linux (GNU)
and macOS. musl is NOT claimed — the SE2a.2 interposition
validations were glibc/macOS libc and no musl CI leg exists.
Host-wide descriptor inheritance and foreign reaping remain
per-host enablement gates for SE3/SE4.

## Plan

1. Contract (exec/mod.rs): custody types + trait extension + ExecResult
   custody token; mock controllable custody; env exclusions (decision 6).
2. Supervisor (exec/unix.rs): cleanup mapping, DrainReport, SIGCHLD
   pre-spawn check, custody registry + registered execution path,
   Settled wording.
3. Executor (exec/unix_shell.rs): UnixShellExecutor (collector +
   mailbox + registry), prepared-env validation, preparation helper.
4. Session barrier integration.
5. Tests (se2a3_unix, unit tests, debt-10 rename), CI, verification.

## SE2a.3-C1 corrective follow-up

The independent SE2A3-E1 evaluation rejected `84d8dcf` (B1–B13 and obligation
closure gaps). The authoritative corrective record, state-transition design,
B1–B13 closure table, updated obligation closure table and verification evidence
are in `tasks/archive/fix-se2a3-c1-corrections-1219-2311.md`; final
implementation revision `171477c972fd49ef1afe210190c6ceac438a084a`, left
unmerged for independent re-evaluation.
