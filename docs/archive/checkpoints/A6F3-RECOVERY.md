# A6f-3 Recovery Document

Purpose: the durable recovery record for the A6f-3 stage (production
adoption of the hybrid span writer for ai.toml edit/remove). It does
not depend on any agent's conversation history or memory. After any
runtime restart, read this file first, then inspect `git status` and
the latest commit, and reconcile the filesystem before resuming.

Last updated: 2026-12-07 (Asia/Shanghai), step (a): the advisory-lock
assessment is recorded below and the lock is adopted.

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

## Advisory-lock assessment (carried requirement 1) — ADOPTED

The window (characterized at A6f-2, in `manage.rs`'s module doc):
each management transaction validates against its own home's fresh
bytes plus a fresh read of the other home, and no operation holds
both files' locks at once — so two simultaneous same-name adds aimed
at *different* homes can both pass validation, yielding a cross-home
duplicate (merge-shadowed deterministically; no send misrouted).

The assessed shape, and the verdict on each element:

- **One lock, acquired first.** A single advisory lock on a
  dedicated target in the configuration directory (the file name
  `gev-management` beside `ai.toml`; its sidecar
  `gev-management.lock` is what is actually locked, through the
  persistence mechanism's new public guard,
  `persist::acquire_lock_guard`). Every public management operation
  (`add_provider`, `edit_provider`, `remove_provider`) acquires it
  before any file transaction. The target is derived from
  `ai.toml`'s parent directory — both homes live in that directory
  (the engine's `paths` module), and the management tests' layout
  matches. The lock target is deliberately NOT either file's own
  sidecar: the inner transactions take those, and re-taking one
  would self-deadlock.
- **Bounded, typed contention.** Acquisition is bounded by the
  strict deadline (2 s, the definition class's own bound). Contention
  past the deadline and an unopenable lock file are typed outcomes
  (`ManageFailure::ManagementLockContended` /
  `ManagementLockUnavailable`), reported in each operation's
  established failure variant with nothing written — never a hang,
  never a silent proceed.
- **File locks only beneath it, never more than one at a time.**
  Verified against the A6f-2 implementation: every operation
  composes its file transactions strictly sequentially (append or
  state transaction, then — separately — the selection transaction);
  each transaction releases its file lock before the next begins.
  No operation holds two file locks simultaneously, and none is
  held while acquiring the management lock (it is already held).
- **No re-entry.** No public management operation calls another;
  the lock is not re-entrant and never needs to be. The one
  outward call in the layer — the edit path's credential-store
  consultation — happens *after* the guard is dropped (the store
  may prompt; no lock of any kind is held across a prompt, the
  A6f-2 discipline extended to the new lock).
- **Why no lock-ordering deadlock can arise.** A deadlock needs a
  cycle of waits. Here the wait graph has one shape: a process
  waits either (a) on the management lock, holding nothing, or
  (b) on a single file lock while holding the management lock and
  making bounded progress toward releasing both. No process ever
  waits on the management lock while holding a file lock, and no
  process ever waits on a second file lock while holding a first —
  so no cycle exists. Writers outside the management layer (the
  panel's own state writes, a hand editor) never take the
  management lock, so they cannot join a cycle either; their writes
  are still handled correctly because every management decision
  reads fresh bytes inside its file transaction (unchanged).
- **Residual, stated plainly.** The lock is advisory: it binds
  gev's management operations and future participants that take
  the join point below — not arbitrary external editors of the
  files. A hand edit landing mid-operation is absorbed by the
  fresh-read discipline exactly as before. What the lock
  eliminates is the *management-versus-management* window, which
  is the window A6f-2 characterized.

**Verdict: the assessment holds; the lock is adopted** for every
public management operation. The race suite is re-pinned (the four
child-process races stay green under serialization) and a
mixed-home race is added: one child adds a name through the
`ai.toml` append path while the other renames a state-home provider
to the same name, pinning exactly-one-lands across homes — the
window's own shape.

## Credential concurrency policy (carried requirement 2)

One policy, one join point. Reference-affecting operations — any
operation that creates or deletes the association between a
provider definition and a stored credential — run under the same
management lock:

- In this stage, the reference-affecting operations are the
  reference-changing edits and the removals whose outcomes compute
  a credential fate; both are public management operations and
  therefore already run under the lock (their fate/reference
  decisions are computed from fresh bytes inside the file
  transaction, beneath the lock).
- The join point for future work is
  `manage::acquire_management_lock` — the public acquisition of
  the same lock, bounded by the same strict deadline with the
  same typed contention outcomes. The credential store's setup
  surface (storing a credential for a provider, deleting a
  credential a definition references — a future stage's work,
  not built here) takes this lock around its reference-affecting
  section, so a credential can never be deleted in the gap
  between a removal's fate scan and its commit, nor created
  against a definition that is mid-rename. No per-operation
  improvisation: a future operation that affects a reference and
  does not take this lock is outside the policy, visibly.

## Audit progress

- Step (a) DONE (this record): advisory lock adopted
  (`persist::acquire_lock_guard` + `manage::acquire_management_lock`),
  all three public operations run under it, the edit path's store
  consultation moved outside the guard, module doc updated (the
  cross-home window bullet replaced by the lock discipline; the
  credential policy recorded). Race suite: the four A6f-2 races
  re-pinned green under serialization; mixed-home race added
  (`a6f3_race_mixed_home_add_and_rename_exactly_one_lands`).
  Targeted batch: `manage::` + `persist::` tests, 63/63.
  One A6f-2 pin flipped, prescribed by requirement 1:
  `a6f2_add_append_failure_never_falls_back_to_state` staged an
  unreachable configuration directory (ai.toml's parent is a regular
  file) and expected the append's failure taxonomy; the management
  lock is now acquired first, so the same condition surfaces as
  `ManageFailure::ManagementLockUnavailable`. The pin's substance
  (typed failure, no fallback write, nothing in state) is unchanged
  and still asserted; the test's comment records the flip.

- Step (b) DONE: `ai_engine/spanwrite.rs` — the A6f-1 probe ported
  to production (scanner, parser mirror with self-check,
  modeled post-states, round-trip-verified verdicts), with the
  ambiguous-comment amendment implemented in the scan (a comment
  block abutting content above it is preserved; blank/header/BOF
  above the block keeps it attached) and the selector operations
  (`span_rewrite_selector` — value-token-only replacement, trailing
  comment survives; `span_clear_selector` — line deletion under
  the seam rule). The probe's own corpus tests in `client` are
  untouched (A6f-1's record); the production suite duplicates the
  corpus against the real writer: 16/16 targeted tests pass,
  including the amended edge cell (the probe's mechanical-rule
  expectation deliberately NOT carried over, per safeguard 4).

- Step (c) DONE: `edit_provider` is fully operational for the
  ai.toml home. `EditDefinition::ReportAndPoint` retired in favor
  of `Edited` / `AlreadyApplied` / `Unmanaged { home, reason }`;
  the file-home edit is one strict verified span transaction
  (`edit_in_file`): `apply_edit` validation and cross-home
  duplicate checks inside the lock, span verdicts mapped to
  outcomes, PostCommitDurability → Edited{durability_uncertain}.
  Selector migration (requirement 3) lives in this layer only:
  a file-home rename's selector rewrite rides the definition
  transaction (same file, atomic); a state-home rename's runs as
  a selection-phase span transaction (`migrate_selector`).
  `EditFacts.selector_migrated` added; selection halves combine
  weakest-wins (`combine_selection`). One A6f-2 pin flipped as
  prescribed: `a6f2_edit_of_a_file_provider_is_report_and_point`
  → `a6f3_edit_of_a_file_provider_lands_via_the_span_writer`
  (its NotFound half retained verbatim). Six new pins: file
  rename migrating selector+pick+override (incl. retry),
  selector naming another provider untouched, state rename
  migrating the selector, unprovable selector failing only the
  selection half, per-entry Unmanaged writing nothing, in-
  transaction validation (duplicate + empty endpoint).
  Targeted batch: `manage::` 45/45.

- Step (d) DONE: `remove_provider` is fully operational for the
  ai.toml home. `RemoveDefinition::ReportAndPoint` retired for
  `Unmanaged { home, reason }`; `RemoveOutcome` gains
  `selector_cleared` and `selection_blocked`. The file-home
  removal is a verified span transaction (aftermath + credential
  fate computed inside the lock over fresh bytes and fresh state
  fallbacks; the selector clearing rides the same write); the
  state-side cleanup (pick, override, block) is a following
  preference transaction (`removal_cleanup_in_state`). The
  state-home removal computes its block inside its own
  transaction and reports whether the selector phase is owed;
  the selector is cleared exactly when the removal changed what
  the name resolves to (a shadowed state entry's removal leaves
  a selector pointing at the standing file entry untouched).
  Retries route through `remove_from_file`'s Absent path, which
  judges owed cleanup/selector work on fresh reads and completes
  it under an AlreadyApplied outcome.
  Requirement 4 landed as designed: state `[[ai_blocked]]`
  records (`BlockedSelection`, `StateOp::SetAiBlocked` —
  selection class, empty list renders nothing, pre-A6f-3 state
  bytes unchanged); engine `AiProviders.selection_blocks`
  (parser never produces them) enforced in `resolve` — the walk
  checks blocks before the list lookup, and the fallthrough is
  guarded for removal blocks only (stand-in is the blocked name,
  or the default standing alone while a block names an absent
  provider); the A6d auth-rejection fallthrough pin is untouched.
  One panel line threads the records into the merged set at
  open (flagged for the report: the smallest extension inside
  the established boundaries; A6g owns panel integration).
  Block lifecycle, all in this layer: set by removals
  (promotion/default + was-selected via pick or selector);
  cleared by an add's activation (all), by a landed edit of the
  blocked name, by a rename whose pick migrates (all) or whose
  definition is re-asserted (own name), and by a later removal
  of the standing definition under the name.
  One A6f-2 pin flipped as prescribed:
  `a6f2_remove_of_a_file_provider_is_report_and_point_and_cleans_nothing`
  → `a6f3_remove_of_a_file_provider_lands_and_cleans_up`.
  New pins: client resolve enforcement (walk, fallthrough,
  model-override non-lift, name-scoping, default stand-in);
  state blocked round-trip; manage — file promotion block with
  a Session::send refusal, state promotion block in-transaction
  + edit lift, selector-selected promotion (clear + block),
  unselected removal sets no block, cleanup-pending retry,
  selector-pending retry, shadowed-selector protection,
  unmanaged removal cleans nothing, add-activation lift.
  Targeted batches: `manage::` + `state::` + `client::` 161/161.

- Step (e) DONE — full verification at tip `9dab828` + this
  record commit. Root suite 259/259. Tui: lib **716** (682
  baseline + 34: step (a) +1 mixed-home race; step (b) +16
  spanwrite; step (c) +6 manage; step (d) +11 — manage 9, client
  1, state 1), bin 7, integration 29 (6+2+5+3+2+9+2). Windows
  expectation: lib 679 + 34 = **713**, total 715 + 34 = 749.
  Goldens byte-unchanged (`git status` clean after the runs).
  All 21 PTY smokes pass at full counts against the corrected
  comments fixture (AI 66, comments 8, comments-view 24, create
  25, find 28, fallback 20/20 — the known fallback flake did not
  fire). `ai_engine/` carries no `crate::` code references (two
  doc-comment mentions only, one pre-existing). No new
  dependencies; no manifests touched; no repo-wide fmt.

## Parent verification (Ether, first-hand, 2026-12-07)

- Commit stack confirmed on the refactor line: `87ccca7` (a),
  `ebc108c` (b), `1dc61ab` (c), `9dab828` (d), `7eff02b` (e) on
  `a2fa8d8`; tree clean.
- Suites re-run first-hand at the final code revision: root 259/259;
  tui lib 716/716, bin 7/7, integration 29/29; zero failures.
- PTY smokes re-run first-hand: 21/21 PASS (comments smoke 8/8 with
  the corrected fixture; the fallback flake did not fire).
- Spot checks: the advisory lock is acquired by all three public
  operations (add/edit/remove) and the join point
  `manage::acquire_management_lock` is public; resolution consults
  `selection_blocks` in the walk in `client.rs`; the flagged panel
  threading is exactly the one assignment block in
  `open_ai_panel` (plus one mechanical field line in a test helper).
- Checkpoints: the five step commits are cherry-picked to
  `wip/a6f3-checkpoint` and pushed; `windows-w5-verify` is
  fast-forwarded to the same tip for Jojo's review and
  cross-platform verification. Expected Windows counts: lib 713,
  total 749.
- Items for Jojo's acceptance review, as flagged by the implementer:
  (1) the one-block threading in `app/ai_panel.rs` that feeds
  recorded blocks into resolution (no panel behavior or wording
  changed; A6g still owns panel integration); (2) the requirement-4
  fallthrough guard covers removal blocks only and fires for the
  default stand-in only when the merged list is exactly the built-in
  default — with state fallbacks present the aftermath is
  NameVacated and no block is set (follows the requirement's letter
  and the A6f-2 aftermath definitions); (3) the panel switcher does
  not clear block records in this stage (records are inert unless a
  selection names the blocked name); clearing is assigned to A6g.

## Exact next action

A6f-3 implementation is COMPLETE on `refactor/app-modularization`
(steps a–e: `87ccca7`, `ebc108c`, `1dc61ab`, `9dab828`, plus this
record commit). Nothing is pushed. The parent verifies
first-hand, cherry-picks onto `windows-w5-verify`, and pushes
the checkpoint; Jojo's Windows verification (expected lib 713 /
total 749) gates acceptance. A6g is out of scope and not begun.
