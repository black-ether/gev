# SE2a.3 — Unix execution integration and custody

- Agent: Ether
- Started: 2026-12-19 18:24 +0800
- Completed: (open)
- Branch: `se2a3-unix-integration-custody` from `shell-execution` at
  `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9` (local and origin verified).
- Governing spec: `SE2A3-IMPLEMENTATION-SPEC.md` (Jojo, 2026-12-19).
  Acceptance checklist: `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
  (obligations 1–8 mandatory, 9–11 deferred debt). Where the spec and
  Ether's design review differ, the spec governs.

## Report (final, at top)

- Outcome: (open)
- What changed:
- How:
- Verification:
- Left over:

## Requirements checklist

- [ ] Cleanup mapping: counted members / failed enumeration / budget
      exhaustion after KILL settlement ⇒ unresolved (leader unreaped,
      `Failed`); `SurvivorsPossible` only for confirmed-empty group.
- [ ] Executor-owned custody registry: bounded capacity + reclaimer
      ensured before fork; lease transfer without Drop cleanup; one
      reclaimer thread; status published before slot release; fairness;
      `shutdown(deadline)` → Drained/Outstanding, admission closes first.
- [ ] Contract: custody status per dispatch, outstanding enumeration,
      bounded shutdown, recorded abandonment; mock controllable states;
      no default converting unknown custody to Reclaimed; `Finished`
      wording → settled (debt 9).
- [ ] Session barrier: releases only after worker joined + result
      delivered + custody Reclaimed (or recorded Abandoned); `poll()`
      never blocks on cleanup; status/cancel/shutdown usable while held.
- [ ] Collector + mailbox: BoundedCollector on the merged pipe;
      supervisor callback only pushes + publishes a coalesced snapshot
      to a bounded mailbox; Session forwards via redaction on `poll()`;
      no per-command forwarder thread; no sink calls on supervisor thread.
- [ ] Final drain accounting: handed/discarded-observed/EOF/stop-reason/
      unobserved-remaining; `Complete` only on clean EOF; debt 10 test
      rename + deterministic final-drain panic staging.
- [ ] Environment (decision 6): remove GEV_TMP_DIR, BASH_ENV, ENV,
      SHELLOPTS, BASHOPTS, CDPATH, PROMPT_COMMAND, PS4, BASH_XTRACEFD,
      BASH_FUNC_*%% from source and additions via env_names_equal;
      credentials last; observable shell effects tested.
- [ ] Pre-spawn: reject ignored SIGCHLD / SA_NOCLDWAIT; validate direct
      prepared env (names/values/duplicates) content-free.
- [ ] Preparation helper (§5) exposed unattached; PATH + env checked together.
- [ ] Tests: se2a3_unix target; custody/fault/barrier/collector/drain/env
      coverage per spec §6; rename the phase-blind final-drain test.
- [ ] CI: unix-dev runs se2a3_unix (Ubuntu + macOS ARM + Intel);
      scope=full once at the final implementation revision.
- [ ] Obligations addendum recorded (1–8, 9–11, per-host gates, musl limit).

## Baseline defects demonstrated (regression-first)

- (to fill as demonstrated)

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
