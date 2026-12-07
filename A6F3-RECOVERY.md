# A6f-3 Recovery Document

Purpose: the durable recovery record for the A6f-3 stage (production
adoption of the hybrid span writer for ai.toml edit/remove). It does
not depend on any agent's conversation history or memory. After any
runtime restart, read this file first, then inspect `git status` and
the latest commit, and reconcile the filesystem before resuming.

Last updated: 2026-12-07 (Asia/Shanghai), at stage start.

## Branches and revisions

- A6f-2 is ACCEPTED and CLOSED (Jojo, 2026-12-07; Windows verification
  passed; Hana's macos-15 CI verification passed). Staged tip:
  `origin/windows-w5-verify` @ `ea9fa47`. Full record:
  `A6F2-RECOVERY.md`.
- Implementation line: `refactor/app-modularization` in
  `~/workspace/rrg-refactor`. Remote WIP branch for this stage:
  `wip/a6f3-checkpoint` (based on `ea9fa47`). `windows-w5-verify` stays
  reserved for the reviewed checkpoint at stage end.
- The refactor line cannot be pushed from this VM (workflow scope —
  see A6F2-RECOVERY.md); checkpoints reach the remote as cherry-picks
  on the WIP branch.

## Scope (ratified at A6f-1 acceptance; brief §2/§8, decision document)

Production adoption of the hybrid span writer for `edit_provider` /
`remove_provider` on ai.toml-defined providers (OD-2, OD-6): scoped to
provable spans; adds stay on the append path; the append gate stands;
no A6a cells are re-homed. Writer rules from the A6f-1 corpus: the
comment-attachment rule (a comment block directly above the header
goes with the entry; blank-separated survives), first-effective-entry
targeting, the auth companion rule (an `api_key_env` edit writes the
current method explicitly when derivation would flip it), the
unmanaged boundary (whole-file and per-entry) reported as such, and —
per Jojo's safeguard — ambiguous comments are PRESERVED rather than
deleted when their attachment is uncertain.

## Carried requirements (Jojo, 2026-12-07, at A6f-3 dispatch)

1. Assess a single management-level advisory lock that eliminates the
   characterized cross-home duplicate-creation window without
   introducing cross-file lock-ordering deadlocks; adopt it if the
   assessment holds, with bounded acquisition and typed contention
   outcomes.
2. Future credential-reference creation and deletion participate in
   the same management concurrency policy (the join point is designed
   and recorded in this stage; reference-affecting operations in this
   stage's scope run under the policy).
3. Resolve the ai.toml selector migration in the management layer
   (not per-host logic) before A6g acceptance: a rename migrates the
   ai.toml `provider = "..."` selector when it names the renamed
   provider; removal handles a selector naming the removed provider.
4. Promotion of a shadowed definition or restoration of the built-in
   default requires EXPLICIT SELECTION before any transmission to the
   different endpoint — disclosure alone is insufficient. (Extends the
   A6d follow-up's selection-block pattern.)
5. Preserve ambiguous comments, unknown fields, formatting, and the
   existing append gate.
6. Preserve truthful partial-success and retry outcomes (§7
   discipline) on all new writer paths.

## Verification bars

- Root 259; tui lib 682 baseline (state the delta per target); bin 7;
  integration 29; goldens byte-unchanged; no new dependencies; no
  repo-wide fmt; `ai_engine/` free of `crate::` code references.
- Expected Windows counts stated per target before staging (A6f-2
  staged expectation: lib 679 / total 715 — the A6f-3 delta adds to
  the verified A6f-2 actuals once Jojo reports them).
- PTY smokes 21/21 (the comments fixture is corrected; see
  A6F2-RECOVERY.md's closing note).
- The stage stops after delivery for Jojo's review and
  cross-platform verification. A6g does not begin.

## Exact next action

Coordinator implements A6f-3 in functional steps on the refactor
line, committing per step; Ether verifies each step first-hand,
cherry-picks to `wip/a6f3-checkpoint`, pushes, and updates this
document. First step: the advisory-lock assessment (requirement 1),
recorded here before adoption.
