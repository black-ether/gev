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

## Follow-up: Jojo's Windows verification of `3b15299` FAILED — corrected

Jojo's Windows run at the staged tip: 726 passed, 6 failed (Hana's
hosted Windows/macOS/Linux CI passed). His inspection identified
the causes; the corrections are commits `7b5f54e` and `bd20729`:

1. Credential fixtures (Windows ACL): `a6g_credential_home`
   (app tests) and `a6g_store_dir` (manage tests) secured their
   directories only under `cfg(unix)`; on Windows the directories
   inherited %TEMP% ACLs the file store's posture rule refuses
   (the E1 finding, recurring in the new fixtures). Both now route
   through the E4 mechanism,
   `gevcard::test_support::apply_controlled_directory_descriptor`,
   on every platform. The remaining A6g fixtures were audited:
   every other A6g credential test reaches the file store through
   one of these two helpers; no other fixture creates a
   file-store directory. Production ACL enforcement is untouched.
2. Setup-outcome assertions: the credential deletion tests'
   fixture setups unwrapped only the outer Result; a refused
   setup (Ok(Refused)) went unnoticed until later assertions
   failed. All four setup sites (two manage, two panel) now
   assert the inner `SetupOutcome::Complete`.
3. Connection test: `a6g_connection_test_discloses_then_reports_both_steps`
   relied on port 9 refusing immediately (~2s poll) — not true on
   Windows. It now runs against the suite's local stub answering
   both steps with a deterministic HTTP 500; the billing
   disclosure and separate-outcome assertions are preserved, and
   the completion wait stays bounded.
4. Shadowed-definition confirmation (Jojo's requirement): a new
   pin covers both shadow shapes. The STATE shape already
   protected the credential; the FILE shape did NOT — the
   parser's first-wins dedup keeps shadowed file entries out of
   the effective list the deletion scan read, so deletion
   proceeded and would have left the shadowed twin dangling on
   promotion. Fixed in production code: the parser's entry
   interpretation is extracted into one shared function, and
   `AiProviders::all_definitions_from_toml_str` exposes the
   un-deduped definitions view (same interpretation; unusable and
   auth-rejected entries excluded); the deletion scan reads both
   views. The effective parse's observable behavior is unchanged
   (the full parser pin set passes unmodified). Adjacent
   observation, NOT fixed here (Jojo to direct): the removal
   path's credential-fate report scans the same deduped list, so
   a credential referenced only by a shadowed file twin would be
   reported Orphaned by a removal — advisory only (removals never
   delete; the deletion boundary itself now refuses), but the
   report can be made exact with the same view.
- Ether's verification of the corrected revision (first-hand):
  root 259/259; tui lib 737 (735 + 2 new pins), bin 7,
  integration 29; zero failures; PTY smokes 21/21 PASS.
  Expected Windows counts: lib 734, total 770. The corrected
  revision is staged on `windows-w5-verify` for Jojo's Windows
  re-verification, after which he performs the manual editor
  verification before accepting A6g.

## Follow-up 2: Windows re-verification of `b729787` — 731 passed, 3 failed

The three remaining failures were the panel credential-form
tests on `a6g_credential_home`; the two delete tests surfaced
`Refused(Policy(Unreadable(PermissionDenied)))`. Root cause
(Jojo's ordering hypothesis, confirmed against `winacl.rs`):
the fixture wrote ai.toml BEFORE applying the controlled
descriptor. The intended descriptor's ACEs are built with
`AddAccessAllowedAce` — no inheritance flags — and replacing
the directory's DACL with the protected descriptor recomputes
the inherited ACEs of files already inside it; the
pre-existing ai.toml, whose DACL was purely inherited, was
left with an empty DACL, so every later read (policy load,
pointer persistence) failed PermissionDenied. The directory
itself passed assessment (the earlier Integrity failure is
gone), and the management fixtures — which apply the
descriptor to the EMPTY directory, so their files are created
afterwards and receive the creator token's default DACL —
pass. Files created later still (state.toml, the management
lock) are in that same post-descriptor class. The correction
is fixture-only: `a6g_credential_home` now creates the config
dir, applies the descriptor, then writes ai.toml — the
management fixtures' sequence. No production code changed; no
enforcement weakened; the credential-form assertions are
untouched. Verified first-hand on Linux: the three tests pass
independently (one by one) and in the full parallel suite
(root 259; tui lib 737, bin 7, integration 29; zero failures).
Expected Windows counts are unchanged: lib 734, total 770.
Note: the prepared credential-fate report patch
(`~/workspace/rrg-a6g-orphan-report-fix.patch`) remains HELD
unapplied — Jojo has not directed its application; the staged
revision does not include it.

## Exact next action

Coordinator implements A6g in functional steps on the refactor line,
committing per step (the state-renderer correction as its own
independent step); Ether verifies each step first-hand, cherry-picks
to `wip/a6g-checkpoint`, pushes, and updates this document.
