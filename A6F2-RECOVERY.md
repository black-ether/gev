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
  637): two runs were attempted. BOTH recorded exactly 536 tests completed,
  0 failures, and no final summary; both processes terminated before
  completion. The completed sets are BYTE-IDENTICAL between the two runs
  (logs: `~/workspace/a6f2-libtest.log`, `~/workspace/a6f2-libtest2.log`).
  Identical completed sets at identical counts across runs with different
  wall-clock profiles indicate a DETERMINISTIC STALL in the remaining
  ~141 tests rather than random restart timing — one or more tests hang
  and occupy the harness thread pool. Prime suspects: the new cross-home
  concurrency tests (the persistence layer uses blocking `File::lock` on
  sidecar lock files; opposite lock ordering across ai.toml/state.toml or
  a double-lock through separate handles would deadlock). NOT YET
  CONFIRMED — see "Unresolved issues".
- No other suites (root, bin, integration) and no PTY smokes have been run
  against the draft.

## Unresolved issues

1. THE 536 STALL (investigation is the immediate next action; do not
   re-run the whole suite blindly):
   - Compute the never-completed set: test binary `--list` minus the 536
     recorded completions.
   - Run the new management and cross-home concurrency tests independently
     with bounded execution time; compare serial (`--test-threads=1`) and
     parallel execution.
   - Investigate deadlocks, inconsistent lock ordering between the two
     homes, indefinite waits, and child-process cleanup.
   - Distinguish confirmed runtime termination from a test that stopped
     making progress, and record the conclusion here.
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
- The 536 stall explained and resolved.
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

## Exact next action

Investigate the 536 stall per "Unresolved issues" item 1: rebuild the lib
test binary, list its tests, diff against the 536 recorded completions,
and run the never-completed new tests (management + cross-home
concurrency) individually under bounded timeouts, serial and parallel.
