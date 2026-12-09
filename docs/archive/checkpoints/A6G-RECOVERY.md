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

## Completion: manual acceptance FAILED at b28d5f2 — the authentication interface, completed (2026-12-07)

Jojo's manual editor verification at `b28d5f2` (automated tests all
passing) exposed an incomplete workflow: the add/edit form could only
create Env/None providers (auth derived from `api_key_env`, credential
always empty), so Ctrl+K — gated on `auth == Stored &&
!credential.is_empty()` — refused for DeepSeek, and stored auth
required hand-editing `ai.toml`. Investigation (code, first-hand):
the OpenRouter row showing credential `moyu-main` originates in
Jojo's persisted definition itself — parse/merge and
`dropdown_target_provider`/`ai_open_credential_form` map 1:1 per
provider, no cross-provider leak exists in code — and that
credential's Moyu-origin binding correctly refused transmission to
OpenRouter's endpoint. No credential was sent to an unintended
endpoint.

Jojo approved the completion proposal WITH CHANGES (brief:
`~/workspace/rrg-a6g-completion-brief.md`, its overriding section
governs): provider-driven credential prompt (not Ctrl+K), Stored the
default with internally generated ids, no billable step in setup,
failure classes distinct, presets = OpenRouter + Custom ONLY (Jojo,
2026-12-07: no DeepSeek preset, no Moyu preset — every other provider
is a Custom setup with a user-supplied endpoint). A6h NOT begun.

### What landed (commits on `windows-w5-verify` + `wip/a6g-checkpoint`)

- `620fd36` (core):
  - `manage::generate_credential_id` — the one new manage-side
    function: slug of the provider name + `-main`, collision-checked
    against the un-deduped `all_definitions_from_toml_str` view plus
    state fallbacks, then `-2`, `-3`, … The id is internal: never a
    form field, never user-managed.
  - Provider form restructured: Preset (OpenRouter / Custom) → Name
    → Base URL → Auth (default Stored; Env reveals the env-name row;
    None shows neither) → Model. Add/edit confirm pass the CHOSEN
    method (plus the generated id for Stored) to
    `manage::add_provider` / `manage::edit_provider` — no derivation
    from the env field, no silent migration in either direction
    (switching away from Stored clears the reference in the
    definition and deletes nothing from the store).
  - Provider-driven prompt: `ai_maybe_prompt_credential` runs when a
    provider is selected (dropdown switch, add-form landing,
    edit-form landing/conversion, panel open). Only a genuinely
    ABSENT stored credential opens the masked key entry
    automatically. StoreUnavailable/Denied/Cancelled/Integrity,
    OriginMismatch and InsecureDestination each report as themselves
    and never prompt. An Env provider whose variable is missing is
    offered conversion to Stored (notice + the Ctrl+K path opens the
    edit form with Stored preselected — an explicit choice). None
    never prompts.
  - On successful storage, model discovery runs automatically
    (`ai_fetch_models` — the `/models` fetch only; no chat request,
    no `test_connection`), the stale cache entry is dropped first,
    and in setup flow the switcher reopens on the discovered models.
    Discovery failure leaves the current-model row and the form's
    Model field as the manual path. Cancelling the prompt (Esc)
    leaves the provider configured but unauthenticated with a
    truthful notice; re-selection reopens it.
  - Key replacement/deletion live in the EDIT form (Replace-key /
    Delete-key rows, Tab-reached; Enter on Model always confirms).
    Deletion shares `ai_delete_credential` with the credential
    form's Ctrl+D — one implementation over
    `manage::delete_stored_credential`. Ctrl+K remains only as an
    optional shortcut (stored) / conversion entry (Env/None).
  - Reused unchanged: `setup_credential`, `delete_stored_credential`,
    `test_connection` (still optional, still two-step disclosed),
    gevcard consent (Withheld first; only the prompt's `y` retries
    Approved), origin binding, the advisory lock, partial-success
    notices. No new dependencies.
- `f028e56` (tests): nine new panel pins (`a6gc_*`) — add-form
  Stored default + generated id, id collision suffix, selection
  prompt + cancel/re-prompt, storage→discovery with NO chat request
  (stub-verified: transcript holds notices only, session history
  empty), store-unavailable and origin-mismatch report their class
  and never prompt, Env-missing conversion offer + Ctrl+K conversion
  landing, None never prompts, edit-form replace/delete key rows.
  One new manage pin for id generation (slug, shadowed-twin and
  state-fallback collisions). Two characterization tests updated for
  the completion's added open-time notices (the Env conversion
  offer; the store-class report) — their original pins (setup-notice
  wording, send refusals) stand, shifted by one notice. The legacy
  form helper and the duplicate-name test were re-driven for the
  Preset-first form.

### Verification (Ether, first-hand, Linux, 2026-12-07)

- Root: 259/259 (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, + 4 + 2 across the remaining targets).
- Tui (cargo test --all-targets): lib 747/747 (737 at b28d5f2 + 10
  new: 9 panel `a6gc_*` + 1 manage generation pin), bin 7/7,
  integration 29/29 (ai_client 6, ai_real_provider 2, ai_session 5,
  ai_stored 3, golden 2, highlight 9, state_cli 2). Zero failures.
  Expected Windows lib count: 744 (747 − the 3 Linux-only lib tests
  the b28d5f2 delta of 737→734 implies); expected Windows total 780.
- PTY smokes (run against this stage's release binary; the harness
  copies in `/tmp/a6gc-smokes` differ from
  `~/workspace/rrg-tui-screenshots` only in the binary path): 20/21
  fully pass — AI smoke 66/66 (its switcher section was re-driven
  for the new Preset-first form, in the canonical
  `~/workspace/rrg-tui-screenshots/pty_ai_smoke.py` as well), arrow
  13/13, chrome 15/15, clip-marker 13/13, comments-view 24/24,
  create 25/25, edit-clipboard 15/15, edit-live 11/11, edit-mouse
  19/19, edit-renumber 13/13, edit-select 23/23, edit-word 23/23,
  edit-wrap 19/19, fallback 20/20, find 28/28, header-colour 14/14,
  state-persistence 13/13, theme-switcher 20/20, truthful-compact
  19/19. The comments smoke passes 7/8 against a RECONSTRUCTED
  `/tmp/tui-comments/sample.rs` (the original fixture was not on
  this VM): the one failure is its exact start-line-gutter string
  for the struct row — a fixture-shape mismatch in a
  display-defaults smoke this stage does not touch, recorded here
  rather than rounded up.
- Secret hygiene: every key string in the new tests/docs is an
  obvious fixture (`sk-…-0001` style) against loopback stubs or dead
  loopback ports; no real credential appears in any log, fixture or
  document produced in this stage. The discovery pin's key goes only
  to a 127.0.0.1 stub in the test process.

### What remains

Jojo's Windows verification (test suite) and his manual acceptance
per the rewritten `A6G-MANUAL-VERIFICATION.md` — clean config, two
providers (OpenRouter preset + one Custom) with separate credentials,
automatic prompts, model selection, switching, persistence across
quitting gev AND the terminal, with no TOML editing, no environment
variables and no Ctrl+K. The orphan-report patch
(`~/workspace/rrg-a6g-orphan-report-fix.patch`) remains prepared,
verified and UNAPPLIED — Jojo's call, independent of this stage.
**A6h NOT begun.**

## Completion follow-up (2026-12-07, Jojo's manual-verification feedback)

Jojo, partway through manual verification of `d167173`, asked why
Ctrl+P/Ctrl+K shortcuts still existed and whether the Auth field is
where the key goes. Presentation fixes only; no behaviour change
beyond removing the redundant shortcut:

- **Ctrl+K removed entirely.** The dropdown handler and the
  `· ^K key` header segment are gone. The Env-missing-variable
  conversion notice now points at the edit form (select the provider,
  ^E edit, cycle Auth to stored, save — the masked key prompt
  follows); it remains an explicit-choice offer, never silent.
  `ai_open_credential_form` and its inner helper are retained (the
  automatic prompt and the edit form's Replace row run through
  them); no ordinary workflow uses a key shortcut.
- **Edit-form key rows relabelled.** The two identical `Stored key`
  rows Jojo saw are now `Replace key` — "Enter — type a new key
  (masked entry opens)" — and `Delete key` — "Enter — delete the
  stored key" (armed: "Enter again — really delete the stored key").
- **Auth hint clarified** for Stored: "how the key is kept, not the
  key itself; after saving, a masked prompt asks for the key" — Auth
  selects the method, it is never where the key is typed.
- Tests updated, none weakened: the two credential-form delete pins
  now rely on the automatically opened prompt (no shortcut presses);
  the Env conversion pin takes the edit-form route the notice
  describes and asserts the new wording (^E to edit, cycle Auth to
  stored). `A6G-MANUAL-VERIFICATION.md` updated to match (dropdown
  header, the two key-row names, the pass-criteria wording).
- Jojo also asked whether gev has a reset option to clean everything
  up — it does not, and the manual's clean-config step was
  incomplete: renaming the config dir aside does not touch keys held
  by the keyring backend (Windows Credential Manager, service
  `gevcard`, username = the credential id), so a re-added provider
  whose generated id collides (e.g. `openrouter-main`) could silently
  resolve the OLD key and the automatic prompt would never appear.
  The manual's §0 now includes deleting the `gevcard` entries from
  Windows Credential Manager (the file backend needs nothing extra —
  `gevcard.toml` renames aside with the folder). Docs only; no code
  change, and no reset feature was added or promised.
- Verified first-hand (Linux): root 259/259; tui lib 747/747, bin
  7/7, integration 29/29 — counts unchanged, so expected Windows
  counts are unchanged (lib 744 / total 780). No real credential
  appears in anything produced. **A6h NOT begun.**

## Completion follow-up 2 (2026-12-07, Jojo's clean-config report)

Jojo, testing from a clean configuration, reported the panel still
saying `OpenRouter · key not set — set OPENROUTER_API_KEY in your
shell, or Ctrl+P to switch provider`, with the switcher row showing
`provider: OpenRouter (active) · key not set`.

### Root cause

"Stored is the default" had only been applied to form-created
providers. The shipped first-run experience was still Env:
`Provider::default_openrouter()` was `AuthMethod::Env` with
`api_key_env = "OPENROUTER_API_KEY"`, and the `AI_TEMPLATE`
OpenRouter entry likewise carried `api_key_env` with no
auth/credential lines. On a clean config the panel therefore opened
on an Env provider, and `ai_setup_notice`/`key_setup_hint` told the
user to set the variable in their shell; the conversion offer
existed only as a second, separate notice.

Two latent gaps surfaced while making the clean-config flow
actually reach the prompt, both in the panel:

- Under `[gevcard] storage = "auto"` with no persisted backend
  pointer, `installed_store` returns `Ok(None)` — no store is
  installed, so a Stored provider resolved `StoreUnavailable`,
  never `CredentialAbsent`: on a truly clean config the automatic
  prompt was unreachable and the store was reported unavailable
  instead. But that state is exactly "no backend chosen yet" (E3:
  the setup flow chooses the backend at the first store and
  persists the pointer), in which nothing has ever been stored —
  absence, not unavailability. The panel now distinguishes the two
  (`ai_no_backend_chosen`: session store absent AND
  `installed_store` returns `Ok(None)`); a policy that cannot be
  read errs there and keeps the store-unavailable report.
- After a first store chose a backend mid-session, the session
  never installed it, so discovery (and sends) would have reported
  the store unavailable until the panel was reopened.
  `ai_after_credential_stored` now re-runs `ai_store_ensure` first.

### What landed

- `Provider::default_openrouter()` and `AiConfig::default()` are
  Stored with credential `openrouter-main` (new constant
  `DEFAULT_CREDENTIAL` — the identifier the template's comments
  always used as the stored example). `api_key_env` keeps naming
  `OPENROUTER_API_KEY`: the template/default equality pins require
  the field, and under `stored` it is never consulted — resolution
  dispatches on `auth` alone (pinned by
  `a6d_resolution_dispatches_on_the_method_alone` and the new
  template pin). It remains only as the documented env alternative.
- The template's OpenRouter entry now writes `auth = "stored"` and
  `credential = "openrouter-main"` lines, and its comments were
  rewritten: they no longer instruct setting `OPENROUTER_API_KEY`
  in the shell to use the default provider; `env` is documented as
  the alternative, and the stale pre-E4 claim that a stored
  provider "still cannot send" is gone.
- `key_setup_hint`'s Env wording now offers both options in the one
  notice: `set <VAR> in your shell, or switch this provider to a
  stored key (^E edit, cycle Auth to stored, save; the masked key
  prompt follows)`. The provider-driven Env notice carries the same
  two options. Existing user-configured Env providers are NOT
  migrated — wording and the shipped default only; their
  resolution behaviour is unchanged.
- Panel open: when the active Stored provider's credential is
  absent (either shape), the setup notice is suppressed and the
  automatic prompt opens instead — the user sees the prompt, not a
  "key not set" lecture. The cancel case keeps its truthful notice
  (the prompt's own). Other classes keep the setup notice, with
  the check's own report after it, as before.

### Pins changed (each traceable to this intended change)

- `client::resolve_key_reads_the_named_variable_at_call_time` —
  its config construction borrowed `AiConfig::default()`'s method;
  it now states `auth: AuthMethod::Env` explicitly. Its subject
  (env resolution reads the named variable at call time) is
  unchanged.
- `app::a6d_stored_provider_opens_with_the_store_notice_and_send_refuses`
  — the fixture's unavailable store is now a bogus `[gevcard]`
  storage policy (a policy error) instead of no `[gevcard]` table:
  the no-table state is the not-yet-set-up state that now prompts,
  so it no longer characterizes an unavailable store. Open notices
  go from 2 to 3 (the policy error is surfaced first, at store
  installation); every original assertion (setup notice names the
  credential and the store, never an env var; send refuses with
  the store wording) stands, at shifted indices.
- `app::a6f1_form_duplicate_check_covers_fallback_names_case_insensitively`
  and `app::a6f1_form_validation_precedes_the_home_decision` —
  both open the panel on homes where the Stored default's key
  prompt now opens automatically; both Esc-cancel it (the
  designed cancel path) before driving the form. All original
  assertions intact.
- NOT changed: `template_parses_to_the_defaults` (it holds because
  `AiConfig::default()` moved with the template), and every pin
  about user-configured Env providers' resolution behaviour.

### New pins

- `client::template_default_provider_is_stored_with_its_credential`
  — pin (c): the shipped template parses to a Stored OpenRouter
  referencing `openrouter-main`, equal to
  `Provider::default_openrouter()`; with `OPENROUTER_API_KEY` set
  and no store installed, resolution is `StoreUnavailable`, never
  the variable's value.
- `app::a6gc_clean_config_default_is_stored_and_prompts_automatically`
  — pin (a): no `ai.toml` at all → the template is created, the
  panel lands on the Stored default, the masked prompt is open
  (setup-flow), no notice mentions a shell, and Esc leaves the
  provider configured but unauthenticated with the prompt's own
  notice saying so.
- `app::a6gc_env_missing_key_notice_offers_both_options` — pin
  (b): an Env provider's open notices include the one notice
  offering both the shell option and the stored-key conversion.
- `app::a6gc_first_store_under_auto_chooses_a_backend_and_discovers_in_session`
  — the no-backend-chosen flow end to end against a loopback
  stub: add a Stored provider (prompt opens), store the key (the
  backend is chosen and its pointer persisted), discovery
  succeeds in the same session, no chat request is sent.

### Verification (Ether, first-hand, Linux, 2026-12-07)

- Root: 259/259 (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, + 4 + 2 across the remaining targets).
- Tui (cargo test --all-targets): lib 751/751 (747 at `05fea10`
  + 4 new pins above), bin 7/7, integration 29/29 (ai_client 6,
  ai_real_provider 2, ai_session 5, ai_stored 3, golden 2,
  highlight 9, state_cli 2). Zero failures. Expected Windows
  counts: lib 748 (751 − the same 3 Linux-only lib tests), total
  784.
- `A6G-MANUAL-VERIFICATION.md` §0/§1 rewritten to the new first
  run: the clean config starts with the default OpenRouter
  already present as Stored and prompting automatically —
  provider 1 is the default via its prompt, provider 2 is the
  Custom add; pass-criteria references updated to match.
- Secret hygiene: every key string in the new pins is an obvious
  fixture against loopback stubs or dead loopback ports; no real
  credential appears in any log, fixture or document produced.
  **A6h NOT begun.**

## Completion follow-up 3 (2026-12-07, Jojo's manual feedback on `39a707d`)

Jojo's clean-slate run PASSED ("okay it worked, finally" — the
Stored-default automatic prompt flow). Four further manual-feedback
items landed in this follow-up; A6h NOT begun.

### Mouse + arrow keys in the AI panel (the original dispatch)

- Provider form: `Up`/`Down` step the focus exactly as
  `Tab`/`BackTab` do (the same wrapping `ai_form_step` over the
  visible rows; Tab's behaviour was already wrap-around).
- Switcher dropdown: rows record render-time hits
  (`ai.dropdown_hits`, the `thinking_hits` pattern, computed in
  `ai_dropdown_lines_and_hits` so the windowing is shared). A plain
  click on a row routes through the same dispatch as Enter on it.
- Provider form: rows record hits at render time
  (`ai.form_hits` in `render_ai_form`). A click focuses a text row
  and places its cursor from the click column (value offset 15 —
  the fixed ` {label:<12}: ` label — mapped back by display width,
  clamped); a click on Preset/Auth cycles it forward; a click on
  the Replace/Delete key rows triggers their Enter actions
  (Delete's two-press arm intact: first click arms, second fires).
- Credential form: unchanged and click-inert; dispatch precedence
  is credential form → provider form → dropdown → thinking
  headers, mirroring the keyboard handlers. Drags still become
  text selections in `press_end` and never reach the click
  dispatch; the chip click and thinking toggles are unchanged.

### Ctrl+T "does nothing" (manual-feedback addition)

`ai_test_connection` and the dropdown handler were intact; three
silent paths read as broken. (a) Ctrl+T with the panel open but
no dropdown/form/credential-form open now arms/runs against the
ACTIVE provider through the same two-press disclosure path;
scrolling does not disarm, any other key does (mirroring the
dropdown). (b) Ctrl+T in the dropdown on the "+ add provider…"
row posts `select a provider row to test its connection`.
(c) The arm is visible in the dropdown itself (see the Del arm
below).

### Enter opens edit; Ctrl+E removed (manual-feedback addition)

- The Ctrl+E handler is deleted. Enter on a dropdown provider
  row is "open this provider": an INACTIVE row switches (the
  existing `ai_switch_provider` path, dropdown stays open); the
  ACTIVE row opens its edit form (`ai_open_edit_form`). The click
  dispatch shares the rule via the single `ai_dropdown_enter`.
- Two carve-outs, both selections rather than edits: while a
  selection block is armed, Enter on ANY provider row stays the
  explicit selection that lifts it (the A6d follow-up / A6f-3
  carried rule — this kept
  `a6d_fix_rejected_state_pick_blocks_the_send_and_a_switch_lifts_it`
  and `a6g_switch_to_a_blocked_provider_lifts_its_block_and_a_send_resolves`
  passing with their drives unchanged); and Enter on the active
  Stored provider whose credential is ABSENT reopens the
  automatic key entry (the provider-driven check runs first), so
  the manual §3 delete-key → re-select flow prompts as written.
- Wording: the dropdown header is now
  `· Enter open · Del remove · ^T test`; `key_setup_hint`, the
  `ai_maybe_prompt_credential` Env notice and the endpoint-changed
  notice all say "open it with Enter" — no user-facing ^E remains.
- Pins whose drives changed (assertions intact):
  `a6g_edit_form_changes_a_model_through_the_management_layer`,
  `a6gc_env_provider_with_a_missing_variable_is_offered_conversion_not_a_prompt`,
  `a6gc_edit_form_replaces_and_deletes_the_stored_key`,
  `a6gc_edit_form_click_replace_and_delete_key_rows` (Ctrl+E →
  Enter on the active row);
  `a6g_edit_form_rename_migrates_the_pick` (its setup now records
  the pick directly as fixture state — Enter no longer
  re-selects the active provider — the migration assertions are
  unchanged); `a6g_remove_of_the_selected_provider_blocks_the_session`
  (its setup records the pick by switching away and back).
  New pins: `a6gc_enter_switches_an_inactive_provider_and_opens_the_active_one_for_edit`
  (incl. Ctrl+E inert), `a6gc_dropdown_click_on_the_active_provider_opens_its_edit_form`,
  `a6gc_enter_on_the_active_stored_provider_with_no_key_reprompts_instead_of_editing`.

### Replace-key row in the switcher (manual-feedback addition A)

- New `DropItem::ReplaceKey`, present only while the ACTIVE
  provider is Stored with a credential reference; placed after
  the "+ add provider…" row, before the model rows. The model
  filter does not apply to it, exactly as it does not apply to
  the provider/add rows. Label: ` replace key — <provider>`.
  For operation keys (Del/Ctrl+T) it targets the active
  provider, like the model rows.
- Enter/click opens the masked entry via
  `ai_open_credential_form_inner(idx, setup_flow=false)`. After
  a successful store, `ai_after_credential_stored` refreshes
  discovery regardless of `setup_flow` (it always did — the flag
  only controls reopening the switcher), so a replace behaves
  like other key stores; the switcher simply does not reopen.
- Pins: `a6gc_dropdown_replace_key_row_is_stored_only_and_the_new_key_resolves`
  (Enter and click both open it; the stored secret afterwards is
  the new key), `a6gc_dropdown_has_no_replace_key_row_for_a_keyless_active_provider`.

### Del "does nothing" — the arm is visible and navigation-safe (addition B)

- Root cause: the removal arm lived only in a transcript notice
  behind the dropdown, and `handle_dropdown_key` disarmed on ANY
  other key — Del → arrow → Del re-armed forever.
- The dropdown now renders the arm itself under the header:
  `press Del again to remove <name> — this cannot be undone`
  (removal), or the Ctrl+T disclosure line when the test is
  armed from the dropdown; the two arms stay mutually exclusive.
- Up/Down no longer disarm either arm (in the dropdown; in the
  panel path, scrolling likewise keeps a Ctrl+T arm). Typing a
  filter char, Esc, Enter and other keys still disarm, as
  before. No existing removal pin relied on arrows disarming
  (checked: the removal pins drive Del, Del consecutively).
- Del on the "+ add provider…" row posts
  `select a provider row to remove it` instead of silence.
- Pins: `a6gc_delete_arm_shows_in_the_dropdown_and_navigation_keeps_it`
  (arm line rendered; Del → Down → Up → Del removes),
  `a6gc_delete_on_the_add_row_notices_and_removes_nothing`.

### Verification (Ether, first-hand, Linux, 2026-12-07)

- Root: 259/259 (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, + 4 + 2 across the remaining targets).
- Tui (cargo test --all-targets): lib 766/766 (751 at `39a707d`
  + 15 new pins: 6 mouse/arrow, 2 Ctrl+T, 3 Enter, 2 replace
  row, 2 Del arm), bin 7/7, integration 29/29 (ai_client 6,
  ai_real_provider 2, ai_session 5, ai_stored 3, golden 2,
  highlight 9, state_cli 2). Zero failures. Expected Windows
  counts: lib 763 (766 − the same 3 Linux-only lib tests),
  total 799.
- AI PTY smoke: NOT run for this follow-up — the smoke script
  hardcodes a release-binary path in another worktree
  (`~/workspace/rrg-tui/...`) and no harness copy survived in
  /tmp; the mouse paths are covered by unit pins driving the
  real `handle_mouse`/`handle_key` dispatch. Disclosed, not
  rounded up.
- `A6G-MANUAL-VERIFICATION.md` updated: mouse/arrow equivalents
  in the conventions, the header quote, §1's replace-row
  mention and edit-form fallback, §3's Enter/Enter drive, §6's
  replace-via-row and the in-dropdown Del arm, §7's Ctrl+T
  without the switcher. Secret hygiene: every key string in the
  new pins is an obvious fixture against loopback stubs or dead
  loopback ports; no real credential appears anywhere.
  **A6h NOT begun.**

## Completion follow-up 4 (2026-12-07, Jojo: "let's simplify the provider setup")

Staged on `windows-w5-verify` / `wip/a6g-checkpoint`: core
`03f12e9`, pins `df316a0`, docs at this section's commit. A panel
UI rework only — every persistence/credential operation still
goes through `manage.rs` / gevcard unchanged; no new management
logic, no new dependencies. **A6h NOT begun.**

### The switcher splits into two dropdowns (+ a preset menu mode)

- `AiDropdown` gains `DropMode { Providers, Models, Presets }`.
  Ctrl+P opens the PROVIDER dropdown: provider rows, the Stored
  active provider's replace-key row, `+ add provider…`. The MODEL
  dropdown lists the active provider's discovered models, the
  current-model row, and the manual-entry row (below). The chip
  click splits by segment: `chip_provider_span` /
  `chip_model_span` are recorded at render; clicking the provider
  segment opens the provider dropdown, the model segment the
  model dropdown.
- **Keyboard route to the model dropdown (the documented one
  choice): Tab / → inside the provider dropdown moves to the
  model dropdown; Tab / ← there moves back.** Both headers state
  it (`Tab models` / `Tab providers`). Ctrl+P always opens the
  provider dropdown (from the model dropdown it steps back to
  providers). Typing a filter char in the provider dropdown also
  crosses to the model list with that filter, as the combined
  list behaved. Esc steps Presets → Providers → closed.
- **The `-/-` rule (documented choice):** the chip renders
  `ask · <provider> · <model>`; with no provider set up the
  provider segment reads `no provider` and the model segment is
  exactly `-/-`, and the model dropdown refuses with a notice
  (`no provider is set up yet — Ctrl+P picks one; models follow`).
  A provider with no model chosen yet keeps the existing
  `(no model)` affordance in the model segment.
- After a successful setup (key stored in setup flow, or a
  provider added), the MODEL dropdown opens — the setup flow's
  landing, as before, now the model list proper.
- Del/Ctrl+T act in the provider dropdown only; in the model
  list / preset menu they answer `provider operations live in
  the provider list — Tab switches lists` (never silent). Arms
  still render inside the dropdown; arrows and list switches do
  not disarm. Block-lift semantics untouched: only provider-row
  selections call `manage::select_provider`; entering the model
  dropdown and picking a model never lift a block (pinned).

### Add provider = preset menu, set-up presets hidden

- `+ add provider…` opens the preset menu (the dropdown's
  Presets mode). A preset is listed only when NOT set up:
  `preset_is_setup` checks the effective provider list by name
  OR by base_url (trimmed, exact) — a differently-named provider
  on the preset's endpoint hides it. With every preset set up
  the menu shows only `Custom…`. There is no greyed-out row and
  no preset path that can end in "provider already exists";
  manage's duplicate validation remains the backstop, reachable
  only through Custom names.
- **Preset pick = key only:** the pick calls
  `manage::add_provider` immediately (preset name + endpoint,
  Auth = Stored, `generate_credential_id`), shows NO form, and
  chains into the existing provider-driven masked key entry;
  after the key stores, discovery runs and the model dropdown
  opens. An add failure is a notice, never a form. Cancel leaves
  the provider configured but unauthenticated (existing).
- **Add-Custom form = Name + Base URL + Auth only** (the Preset
  and Model rows are gone). Confirm → `add_provider` → key entry
  → discovery → model dropdown, exactly like the preset path.
  Note (observed while pinning): against a config whose ai.toml
  ends in a `[gevcard]` table, the append gate declines and
  manage persists the definition in state.toml — the notice
  says so; pre-existing manage behaviour, unchanged.

### Forms: the Model row is gone; preset providers get the minimal edit

- `FormField::Preset` and `FormField::Model` are deleted. Model
  choice lives only in the model dropdown and its new
  **manual-entry row**: shown when discovery failed or returned
  nothing, it opens a single-field prompt (prefilled with the
  current model) whose confirm saves through the same
  per-provider persistence as a pick (`state_ai.set_model` +
  persist + re-apply); an empty entry saves nothing.
- A provider matching a preset (name OR endpoint, vs any
  non-Custom preset) opens the **minimal edit view** (Jojo's
  sketch): an `API KEY:` header, Replace key / Delete key rows
  (Stored only), and the Auth row — cycling Auth to Env reveals
  the env-name field, to None hides the key rows. Name, Base URL
  and Model are never shown and never sent in the edit spec
  (`preset_provider` short-circuits them; the form's dirty check
  likewise ignores them).
- A Custom provider's edit keeps Name + Base URL + Auth (+ env
  field, + key rows). In every form, Enter on the last non-key
  row confirms (for Env auth that is the env-name field itself —
  it is the final row; the PTY smoke drive found this the hard
  way and now exercises it).

### Pins

New (6): `a6gc_preset_menu_hides_a_setup_preset_by_name_and_by_url`
(menu contents by name, by URL, and when absent),
`a6gc_preset_pick_creates_the_provider_with_no_form_and_prompts_for_the_key`,
`a6gc_preset_provider_edit_shows_only_key_rows_and_auth` (rendered
hit list is exactly [ReplaceKey, DeleteKey, Auth] under the
`API KEY:` header), `a6gc_no_provider_chip_shows_dash_and_model_dropdown_refuses`,
`a6gc_manual_model_entry_saves_a_typed_model_when_discovery_failed`,
`a6gc_setup_flow_opens_the_model_dropdown_after_the_key_stores`.

Drives updated, assertions intact where the behaviour still
exists: `dropdown_lists_providers_then_models_and_a_pick_persists_the_override`
(split lists), `dropdown_after_a_failed_fetch_shows_the_error_and_the_current_model`
(error rows now in the model list, manual row added),
`a6g_model_pick_on_a_blocked_provider_lifts_nothing` (Tab to the
model list; the lift assertions unchanged),
`a6g_edit_form_rename_migrates_the_pick` (Enter on Auth confirms),
`a6gc_edit_form_replaces_and_deletes_the_stored_key`,
`a6gc_env_provider_with_a_missing_variable_is_offered_conversion_not_a_prompt`,
`a6gc_first_store_under_auto_chooses_a_backend_and_discovers_in_session`,
the follow-up-3 mouse/Enter pins, and the shared `form_add_provider`
helper (menu → Custom… walk). One pin's asserted behaviour was
REMOVED by this spec and the pin rewritten to state the new one:
`a6g_edit_form_changes_a_model_through_the_management_layer` →
`a6g_model_change_lives_in_the_model_dropdown_not_the_edit_form`
(the edit form renders Name + Base URL + Auth only; a dropdown
pick persists as the state override and leaves the definition's
model untouched).

### Verification (Ether, first-hand, Linux, 2026-12-07)

- Root: 259/259 (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, property 4, snapshots 2).
- Tui (`cargo test --all-targets`): lib 772/772 (766 at
  `d3629b6` + 6 new pins), bin 7/7, integration 29/29
  (ai_client 6, ai_real_provider 2, ai_session 5, ai_stored 3,
  golden 2, highlight 9, state_cli 2). Zero failures. Expected
  Windows counts: lib 769 (772 − the same 3 Linux-only lib
  tests), tui total 805.
- AI PTY smoke: RUN for this follow-up — 67/67 checks passed
  against the release binary built from this tree (scratch copy
  + log in `~/workspace/a6g-followup4-smoke/`; the harness at
  `~/workspace/rrg-tui-screenshots/pty_ai_smoke.py` had its BIN
  repointed only in the scratch copy, but its switcher drives
  were updated in place for the split: Tab to the model list,
  the preset-menu check — one check more than follow-up 3's 66 —
  the Custom… pick, and the reduced form confirmed from the
  env-name row). This also closes the follow-up-3 section's
  "smoke NOT run" disclosure for that follow-up's tree (run
  separately at 66/66; see the follow-up-3 smoke scratch).
- `A6G-MANUAL-VERIFICATION.md` updated: the two-dropdown
  conventions + Tab route, §1's model-dropdown landing and the
  manual-entry fallback, §2 rewritten for the preset menu (with
  the hidden-OpenRouter expectation called out) and the reduced
  Custom form, §3's minimal preset edit view, §6's model rule,
  §7's provider-list-only Del/Ctrl+T. Secret hygiene: every key
  string in the new pins is an obvious fixture against loopback
  stubs or dead loopback ports; no real credential appears
  anywhere. **A6h NOT begun.**

## Completion follow-up 5 (2026-12-07, Jojo: "can we just add it in the same page?")

Jojo: "the masked key still come up after the provider setup, can we
just add it in the same page?" — and his field-order correction for
the custom form: **Name → Base URL → API key → Auth**. The masked
key entry is now a row in the setup page/form itself; the separate
credential form no longer opens during ADD/SETUP. It remains only
for (a) the provider-driven re-prompt when an existing
unauthenticated Stored provider is selected, and (b) Replace key
from the edit view / the switcher's replace-key row.

### Design

- **Custom add form** (ProviderForm, mode Add): rows are exactly
  Name → Base URL → API key → Auth under Stored. The API-key row
  is masked (one bullet per char; the raw key is never rendered —
  pinned against the drawn buffer). Cycling Auth to Env removes
  the key row and reveals the env-name row AFTER Auth (its
  dependent field); None shows neither. ONE confirm (Enter on the
  last row) runs `manage::add_provider`, then — if a key was
  typed — the key store. The typed key is pre-validated before
  anything is created (control chars; endpoint origin), using the
  credential form's own checks, so an unstorable key fails the
  confirm with nothing created.
- **Preset pick** opens a minimal **setup page** (mode
  PresetSetup): the preset's name as title, rows exactly
  [API key, Auth] (Auth cyclable; Env reveals the env row after
  Auth; None removes the key row). NOTHING is created before its
  confirm — Esc leaves no provider behind (follow-up 4's
  pick-creates-immediately behaviour is replaced). Its confirm
  runs the same add chain as the custom form's.
- **Create-then-store, consent inside the page.** The order is:
  create the provider, then store the key. The plaintext-consent
  prompt arms INSIDE the provider form (same wording as the
  credential form's; only its own 'y' retries with Approved). A
  non-'y' answer stores no key and does NOT roll the provider
  back — it stays created-but-unauthenticated with the truthful
  notice, and a later confirm on the reopened form retries ONLY
  the store (the form records the created credential reference;
  the provider is never re-added). An empty key row on confirm
  creates the provider unauthenticated, no error, and the
  provider-driven re-prompt on selection remains the fallback.
  Partial-success notices keep the existing wording classes
  (stored / was already stored / stored — durability
  unconfirmed / pointer-failed partial), all emitted by the
  shared helper.
- **One store implementation.** The store-with-consent step is
  factored into `ai_store_key` (envelope under the origin
  binding, consent threading, landed-outcome notices); the
  credential form's save and the provider form's same-page store
  (`ai_form_store_key`) both call it. No duplicated credential or
  management logic; `manage.rs`/gevcard untouched.

### Pins

New: `a6gc_setup_page_consent_declined_stores_no_key_and_keeps_the_provider`
(the consent consequence above),
`a6gc_empty_key_confirm_creates_an_unauthenticated_provider_in_both_setup_flows`,
`a6gc_add_form_env_order_places_the_env_row_after_auth`
([Name, BaseUrl, Auth, Env]).
Rewritten: `a6gc_add_form_stored_default_generates_the_id_and_prompts_for_the_key`
→ `a6gc_add_form_stored_default_stores_the_key_typed_on_the_same_page`
(exact Stored field order [Name, BaseUrl, ApiKey, Auth] via the
rendered row hits; the raw key asserted absent from the drawn
buffer and from state.toml; in-form consent; the key resolvable
after one confirm; the credential form asserted never open), and
`a6gc_preset_pick_creates_the_provider_with_no_form_and_prompts_for_the_key`
→ `a6gc_preset_pick_opens_a_setup_page_and_creates_nothing_before_confirm`
(rows [ApiKey, Auth]; Esc creates nothing; confirm creates +
stores; persistence/resolution assertions intact).
Drives updated for the new field order, assertions intact:
`a6gc_add_form_generated_id_steps_past_an_existing_reference`
(empty key row stepped over; asserts no credential form opens),
`a6gc_first_store_under_auto_chooses_a_backend_and_discovers_in_session`
(key typed in the form; in-form consent check),
`a6gc_form_up_down_arrows_step_focus_like_tab` (focus order now
passes through ApiKey), `form_rejects_a_duplicate_name_and_an_empty_endpoint`,
and the shared `form_add_provider` helper. One production fix the
new order required: cycling Auth re-lands the focus on the Auth
row (the visible rows move with the method, so the row's index
changes under the focus).

### The disappearing-OpenRouter investigation — CLOSED at Jojo's call

Follow-up 5's session first investigated Jojo's
disappearing-OpenRouter report: NOT reproduced on Linux across
four panel-level variants (template config, both add paths, both
landings, restart, discovery+model pick+switching); no speculative
fix shipped. Jojo has since waived the diagnosis — his words:
"leave it be then, not a big issue" — so the investigation is
CLOSED at his call: no fix shipped, and no diagnosis is awaited
any more; if it recurs he will reopen it. (The keyring backend
path cannot be exercised on this VM.)

### Verification (Ether, first-hand, Linux, 2026-12-07)

- Root: 259/259 (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, property 4, snapshots 2).
- Tui (`cargo test --all-targets`): lib 775/775 (772 at
  `aa87115` + 3 net new pins), bin 7/7, integration 29/29
  (ai_client 6, ai_real_provider 2, ai_session 5, ai_stored 3,
  golden 2, highlight 9, state_cli 2). Zero failures. Expected
  Windows counts: lib 772 (775 − the same 3 Linux-only lib
  tests), tui total 808.
- AI PTY smoke: RUN — 67/67 checks passed against the release
  binary built from this tree (scratch copy + log in
  `~/workspace/a6g-followup5-smoke/`; the canonical harness at
  `~/workspace/rrg-tui-screenshots/pty_ai_smoke.py` updated in
  place for follow-up 5's form order — its switcher session adds
  the second provider as Env, stepping over the new API-key row).
  Honest scope note: the smoke's add drive exercises the new
  field ORDER (it steps over the key row), but it does not type a
  key into the same-page row — that path is covered by the unit
  pins above, not by the smoke.
- `A6G-MANUAL-VERIFICATION.md` updated: a same-page-key-entry
  convention note (follow-up 5), and §2 rewritten (four-row form
  in the new order, key typed in the form, consent inside the
  form, preset-pick parenthetical now describes the setup page).
  §0/§1 and §3 are unchanged in substance — provider 1's setup
  and the on-purpose re-prompt still use the credential form,
  which is exactly the surface that remains for an existing
  provider. Secret hygiene: every key string in the new pins is
  an obvious fixture against loopback stubs or dead loopback
  ports; no real credential appears anywhere. **A6h NOT begun.**
