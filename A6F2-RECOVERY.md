# A6f-2 Recovery Document

Purpose: this file is the durable recovery record for the A6f-2 stage. It does
not depend on any agent's conversation history or memory. After any runtime
restart, read this file first, then inspect `git status` and the latest
commit, and reconcile the actual filesystem state against this record before
resuming.

Last updated: 2026-12-07 (Asia/Shanghai), at the strategy change ordered by
Jojo: feature implementation is PAUSED; the work proceeds by incremental
audit under a restart-resilient workflow (see "Workflow rules" below).

## Branches and revisions

- Local implementation line: `refactor/app-modularization` in
  `~/workspace/rrg-refactor`. Draft implementation checkpoint: `ce6c539`
  ("WIP checkpoint: A6f-2 partial state inherited from interrupted
  implementer"). This commit is NOT reviewed and NOT accepted.
- Remote WIP branch: `wip/a6f2-checkpoint` — the recoverable copy of the
  draft, based on `origin/windows-w5-verify` @ `1b98b34` (the A6f-1 verify
  tip) with the draft cherry-picked, because a direct push of the refactor
  line is rejected by GitHub: its history introduces
  `.github/workflows/test.yml` changes (commits `46aae92`, `6efb0ae`) and
  this VM's token lacks the `workflow` scope. The WIP branch's tree is
  verified identical to the refactor line's tree at the corresponding
  checkpoint EXCEPT `.github/workflows/test.yml`: the refactor line
  carries the W4 `tui-test` job (from `6efb0ae`) that the verify base
  does not have — that difference is deliberate, and it is what makes
  the WIP branch pushable from this VM.
- `windows-w5-verify` is RESERVED for reviewed checkpoints only. Nothing
  from the A6f-2 draft goes there until Jojo's review.
- Known-good programme checkpoint: tag `checkpoint/post-w6-known-good`.

## Completed work

- A6f-1 (characterization + writer assessment + decision document) is
  COMPLETE and ACCEPTED by Jojo 2026-12-07; Windows and macOS verification
  passed. Verify tip `1b98b34`.
- All six A6f-1 decisions are RATIFIED by Jojo (2026-12-07):
  OD-1 identity = I-3; OD-2 writer = hybrid (A6f-3 scope); OD-3 rename with
  mandatory pick/override migration; OD-4 orphan reporting only; OD-5
  `test_connection` is an engine operation in A6f-2; OD-6 all provable
  file-defined providers are manageable (A6f-3 scope for ai.toml
  edit/remove).
- Six safeguards from Jojo bind A6f-2 (recorded in `~/workspace/`
  `rrg-a6f-brief.md`, addendum 2026-12-07): (1) removal discloses promotion
  of a shadowed definition or restoration of the built-in default — never
  silently authorize transmission to a different endpoint, even under the
  same provider name; (2) cross-home concurrency is characterized;
  (3) definition vs selection/override partial-success outcomes stay
  distinct; (4) A6f-3 writer preserves ambiguous comments (forward record);
  (5) state nested-unknown gap stays deferred — semantic preservation is
  the eventual standard, byte-exact state formatting and a state span
  writer are NOT mandated; (6) `test_connection` preserves endpoint
  binding, credential redaction and redirect restrictions, and its
  potentially billable chat step is disclosed before invocation.

## Partially implemented work (UNAUDITED draft)

Commit `ce6c539` was written by an implementer whose session was killed by
a daemon restart; a second implementer was killed the same way before
changing any file. The draft was checkpoint-committed by Ether to preserve
it. It compiles; it is NOT accepted, and no part of it is reviewed yet.

Contents of the draft (5 files, +3,396/−20 lines):

- `tui/src/manage.rs` — NEW, 2,851 lines: the provider-management layer
  (operations, outcomes, validation, and its tests).
- `tui/src/ai_engine/client.rs` — `test_connection` and its tests
  (`a6f2_test_connection_*`).
- `tui/src/ai_engine/mod.rs`, `tui/src/lib.rs` — wiring/exports.
- `tui/src/state.rs` — changes in support of selection/override handling
  (124 lines changed; exact role to be confirmed in audit).

## Audit plan (Jojo, 2026-12-07 — audit each area separately)

1. Management contract and validation.
2. Cross-home concurrency and transaction boundaries.
3. Provider addition.
4. Provider editing and rename migration.
5. Provider removal and credential-reference reporting.
6. Connection testing.
7. Partial-success recovery.

For each area: verify against `~/workspace/rrg-a6f-brief.md` (§1, §3, §4,
§5, §7, §8, §9 and the 2026-12-07 addendum) and
`~/workspace/rrg-a6f1-decision.md`; run that area's targeted tests in a
bounded batch; record the result here against the exact revision; commit
and push the checkpoint to `wip/a6f2-checkpoint`. Avoid rewriting sound
code; the draft is not accepted merely because it compiles.

## Verification results so far

- `cargo check --tests` at `ce6c539`: CLEAN.
- Lib test suite (677 tests at `ce6c539`; baseline before the draft was
  637): two runs recorded exactly 536 tests completed, 0 failures, no
  final summary, with BYTE-IDENTICAL completed sets (logs:
  `~/workspace/a6f2-libtest.log`, `~/workspace/a6f2-libtest2.log`).
- THE 536 STALL IS RESOLVED (2026-12-07). Root cause: a bug in the
  draft's own race-test harness, NOT in production code and NOT the
  runtime. The four `a6f2_race_*` tests re-invoke the test binary as
  child processes, passing a spec `"<test-path>:<role>"` in the
  `GEV_MANAGE_CHILD` env var; the child branch parsed it with
  `spec.split_once(':')`, which splits at the first colon — inside
  `manage::tests::...` — so `want_test` was `"manage"`, never matched,
  and every child re-entered the parent branch and spawned its own
  children: unbounded recursive process spawning. The tree starved the
  suite at a deterministic point (536) and left 10,501 orphan
  `gev-manage-race-*` directories in /tmp (cleaned up 2026-12-07; the
  process floods may also have contributed to the day's runtime
  instability — noted as a possibility, not established).
- Fix: one line, test code only — `split_once(':')` → `rsplit_once(':')`
  in `child_main` (the role is the final segment). After the fix: all
  four race tests pass standalone in under a second each; the manage
  module passes 33/33 serially; the FULL lib suite passes 677/677 in
  parallel, 0 failures, 24.83s (log: `~/workspace/a6f2-libtest3.log`);
  zero leftover test directories. The race assertions hold under the
  fixed harness — the first positive evidence for audit area 2 (the
  cross-home operations raced correctly in all four scenarios), though
  the formal per-area audit below still stands.
- No other suites (root, bin, integration) and no PTY smokes have been run
  against the draft.

## Unresolved issues

1. (RESOLVED 2026-12-07 — see "Verification results so far". The stall
   was a deterministic test-harness defect, distinguished from runtime
   termination by: identical completed sets across runs, all four race
   tests hanging standalone, a remove test passing standalone, 10,501
   orphan test directories, and the full suite completing in 24.83s
   after a one-line harness fix.)
2. Runtime instability: the VM/daemon restarted repeatedly on 2026-12-07,
   killing two implementer sessions and several test runs. Build artifacts
   are not durable across restarts (`tui/target/debug/deps/` was found
   missing twice while sources and git objects persisted). Expect partial
   rebuilds after a restart.
3. The refactor line cannot be pushed from this VM (workflow scope, see
   "Branches and revisions"). Jojo's standing options: push commit
   `6efb0ae` himself or run `gh auth refresh -s workflow` for this VM.

## Remaining requirements for A6f-2 acceptance

- All seven audit areas verified against the brief and the six safeguards.
- ~~The 536 stall explained and resolved.~~ DONE 2026-12-07.
- Final regression at the audited final revision: root suite (baseline
  259), tui suites (lib baseline 637 + audited delta; bin 7; integration
  29), Windows-expected counts stated per target, goldens byte-unchanged,
  `ai_engine/` free of `crate::` references, no new dependencies, no
  repo-wide fmt.
- The 21 PTY smokes as the parity net (the editor is untouched by A6f-2;
  any smoke delta is a finding).
- Only then: stage the reviewed checkpoint to `windows-w5-verify` for
  Jojo's review and Windows verification. A6f-2 is NOT complete until the
  evidence supports acceptance. A6f-3 does not begin.

## Workflow rules (restart-resilient, from Jojo 2026-12-07)

- After every major functional step: run the relevant targeted tests,
  commit, push the checkpoint to `wip/a6f2-checkpoint`, and update this
  document with the verification status and the exact next action.
- After every restart: read this document, inspect `git status` and the
  latest commit, reconcile the filesystem before resuming.
- Never leave an entire implementation stage uncommitted.
- Run suites in smaller, independently recorded batches while the
  environment is unstable; preserve each result against its exact source
  revision; re-run batches invalidated by later changes.
- If full verification becomes impossible, stage a clearly labelled
  provisional revision for Jojo's Windows testing and Hana's
  cross-platform verification, and report precisely what is unverified.

## Audit progress

- Test-harness safeguard (Jojo, 2026-12-07): DONE. The race-child gate
  in `manage.rs` now fails explicitly when the `GEV_MANAGE_CHILD` marker
  is present but malformed (no separator, missing/unknown role) or names
  a different test — it never falls through to parent behavior. The gate
  is a pure function (`child_spec_for`) with five pins (absent marker,
  matching marker, role-less spec, unknown role, foreign test name).
  Child waits were already bounded (120s per child in `wait_child`, 30s
  rendezvous) and are unchanged. Verified: manage module 38/38 (33 + 5
  new), zero leftover test directories.

## Exact next action

Begin audit area 1 (management contract and validation) per the audit
plan: read `tui/src/manage.rs` in full against brief §1/§7 and the
safeguards, run the area's targeted tests as a bounded batch, record the
result here against the exact revision, then commit and push the
checkpoint. Areas 2–7 follow in order; area 2 already has preliminary
positive evidence from the stall investigation (four race scenarios
green under the fixed harness) but still requires its own audit pass —
in particular whether validation reads the effective two-home set at the
decision point, and what residual cross-home window remains.
