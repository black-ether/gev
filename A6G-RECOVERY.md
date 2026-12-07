# A6g Recovery Document

Purpose: the durable recovery record for A6g (editor integration:
the AI panel adopts the shared management engine). It does not depend
on any agent's conversation history or memory. After any runtime
restart, read this file first, then inspect `git status` and the
latest commit, and reconcile the filesystem before resuming.

Last updated: 2026-12-07 (Asia/Shanghai), at implementation
completion (Ether's verification + checkpoint staging remain).

## Progress (2026-12-07, implementation line)

All five steps are implemented and committed on
`refactor/app-modularization`:

- Step 0 — `238c779`: state-renderer preservation of unknown keys
  nested in `[[ai_providers]]` entries (independent commit; the
  A6f-1 evidence pin flipped to a preservation pin, plus shape
  round-trip pins). tui lib 716 → 717.
- Step 1 — `1b94453`: NameVacated removals of the selected provider
  set a block (both homes + the file-home retry path); the resolve
  fallthrough guard generalized to any stand-in. Lib 717 → 720.
- Step 2 — `4ef991e`: `manage::select_provider` (pick + name-scoped
  block lift in one transaction) and the panel switcher's adoption
  (reload/re-resolve, Pending retry on the poll path, lift
  announced). Lib 720 → 724.
- Step 3 — `7e3c03d`: credential wrappers under the management
  lock (`setup_credential`, `delete_stored_credential` — reference
  check inside the lock) and the panel's masked credential form
  (Ctrl+K; explicit consent prompt on PlaintextNotApproved;
  Ctrl+D deletion with the store's outcome classes). Lib 724 → 730.
- Step 4 — `db39d63`: panel operations adoption — add/edit/remove/
  connection-test all through manage; the panel's own validation,
  duplicate check, append/fallback hand-off and push deleted;
  edit (Ctrl+E), remove (Delete ×2), and connection test (Ctrl+T
  ×2, billing disclosure first) are new panel surfaces in the
  panel's existing idiom; `ai_reresolve` factored out of the open.
  Lib 730 → 735.
- Step 5: `A6G-MANUAL-VERIFICATION.md` (this stage's acceptance
  deliverable) + full verification (below).

Verification status at implementation completion (Linux, this VM):
tui lib 735/735; the remaining suites and the 21 PTY smokes are
recorded in the implementer's report to the coordinator. Windows
expectation: lib 732 / total 768 (the +19 Linux delta over the
A6f-3 close applied to the verified Windows lib 713 / total 749).
NOT yet accepted: Jojo's Windows run (with the manual procedure)
and Hana's macOS verification gate acceptance, as with every A6
stage. A6h has not begun.

## Branches and revisions

- A6f-3 is ACCEPTED and CLOSED (Jojo, 2026-12-07; Windows and macOS
  verification passed). Staged tip: `origin/windows-w5-verify` @
  `a46d46a`. Records: `A6F2-RECOVERY.md`, `A6F3-RECOVERY.md`.
- Implementation line: `refactor/app-modularization` in
  `~/workspace/rrg-refactor`. Remote WIP branch: `wip/a6g-checkpoint`
  (based on `a46d46a`). `windows-w5-verify` stays reserved for the
  reviewed checkpoint at stage end. The refactor line cannot be
  pushed from this VM (workflow scope); checkpoints reach the remote
  as cherry-picks on the WIP branch.

## Scope

The editor's AI panel adopts the A6f management layer: provider
add/edit/remove/rename, provider switching, model discovery,
connection testing, and gevcard credential setup/deletion route
through `manage.rs` and the engine operations. The panel keeps
presentation only — forms, wording, notices. No validation,
persistence, credential-resolution, or provider-management logic is
duplicated in the panel. Existing panel behavior is preserved except
where a management outcome's truthful reporting requires a notice
the old flow could not express.

## Carried requirements (Jojo, 2026-12-07, at A6g dispatch)

1. Explicit provider selection lifts applicable provider blocks;
   model selection does not. (The A6f-3 block records' lifecycle
   completes here: the panel switcher's explicit provider selection
   routes through the management layer, which performs the lift.)
2. NameVacated: removing an active provider must not implicitly
   authorize transmission to another provider — whether the
   replacement is a state fallback, a shadowed definition, or the
   built-in default. (Extends the A6f-3 block rule beyond
   Promoted/DefaultRestored aftermaths.)
3. Credential-reference creation and deletion participate in the
   management-level concurrency policy (the advisory lock whose join
   point A6f-3 exposed as `manage::acquire_management_lock`).
4. Unknown nested state data is preserved semantically (the deferred
   A6f-1 state-renderer gap: unknown keys nested inside
   `[[ai_providers]]` entries). Semantic preservation, not byte-exact
   formatting, and no state span writer — as previously agreed.
   This correction is INDEPENDENTLY checkpointed (its own commit and
   verification, separable from the integration steps).
5. Preserve masked credential entry, explicit plaintext consent,
   actionable errors, and truthful partial-success reporting in the
   editor flows.

## Acceptance deliverable

A concise manual verification procedure through the actual editor
interface — provider creation, credential storage, connection
testing, authenticated conversation, restart persistence, editing,
switching, removal — with the expected outcome at each step, for
Jojo's Windows acceptance run. Delivered as
`A6G-MANUAL-VERIFICATION.md` in this repository.

## Verification bars

- Root 259; tui lib 716 baseline + stated delta per target (Windows
  expectation derived from the verified lib 713 / total 749);
  bin 7; integration 29; goldens byte-unchanged; no new
  dependencies; no repo-wide fmt; `ai_engine/` free of `crate::`
  code references.
- PTY smokes 21/21 at full counts (the AI smoke is the panel parity
  net); new panel-visible behavior is covered by smokes where
  practical, otherwise by the manual procedure — stated explicitly.
- The stage stops after delivery for Jojo's review and
  cross-platform verification. A6h does not begin.

## Parent verification (Ether, first-hand, 2026-12-07)

- Commit stack confirmed: `238c779` (step 0, independent),
  `1b94453` (1), `4ef991e` (2), `7e3c03d` (3), `db39d63` (4),
  `c6e6623` (5) on the A6g recovery-docs commit; tree clean.
- Suites re-run first-hand at the final revision: root 259/259;
  tui lib 735/735, bin 7/7, integration 29/29; zero failures.
- PTY smokes re-run first-hand: 21/21 PASS (AI smoke 66/66;
  comments 8/8 with the corrected fixture).
- Spot checks: the panel contains no call to the low-level
  `append_provider` (grep-verified); the old panel-side
  validation/duplicate/persist path is deleted, as reported.
  `A6G-MANUAL-VERIFICATION.md` read and confirmed against the
  panel's actual labels and notices.
- Checkpoints: the six step commits are cherry-picked to
  `wip/a6g-checkpoint` and pushed; `windows-w5-verify` is
  fast-forwarded to the same tip for Jojo's review and
  cross-platform verification. Expected Windows counts: lib 732,
  total 768.
- Notes for the acceptance review (from the implementer's report,
  verified as far as this VM allows): (1) two pins flipped, both
  prescribed — the A6f-1 unknown-nested-drop evidence pin became a
  preservation pin (carried req 4), and an A6c-2 transaction-count
  expectation went 2 → 1 because a state-home add and its activation
  now land in one management transaction instead of the panel's old
  two-step write (the bounded-writes intent holds); (2) the add
  outcome `AlreadyCommitted` carries no home in the management type,
  so its panel notice is home-neutral where the old flow named
  ai.toml; (3) one test whose harness separates HOME from the state
  path caused the empty `gev-management.lock` sidecar to be created
  in this VM's real `~/.config/gev/` during test runs — the lock's
  designed first-use behavior; no real config content was touched.

## Exact next action

Coordinator implements A6g in functional steps on the refactor line,
committing per step (the state-renderer correction as its own
independent step); Ether verifies each step first-hand, cherry-picks
to `wip/a6g-checkpoint`, pushes, and updates this document.
