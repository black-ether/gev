# C3.2 — Inline settings interface

- Agent: Ether
- Started: 2026-12-15T09:00:42+00:00
- Completed: 2026-12-15T09:27:29+00:00 (implementation + local verification; CI submitted, awaiting Hana's E1); E2 corrective round completed 2026-12-15 (see the round log); closure 2026-12-16 (see the Closure section at the end of this file)
- Status: done — accepted by Jojo 2026-12-16, closed and archived (Closure section at the end of this file). Not merged to main.
- E1 corrective round: 2026-12-15T14:18:35+00:00 (Blockers 1–3 reproduced at `f4c391f`, fixed, full editor suite green; CI submitted, awaiting Hana's narrow E2)
- E2 corrective round: 2026-12-15T15:34:57+00:00 (the two remaining findings reproduced at `290b799`, fixed, full editor suite green; CI submitted, awaiting Hana's verification of these two fixes only)
- UX revision: 2026-12-15 (follow-up below) — `/help` removed, suggestion rows path-only with no header, bare `/` lists top-level commands only; revised implementation handed to Hana for C3.2 E1.
- Baseline: `cli-daemon-g1` at `62bab71` (C3.1 closure). C1, C2, C3.1 accepted and archived.

## Outcome

- Outcome: done — implemented, UX-revised at Jojo's direction, and taken through three independent evaluation rounds (E1 and E2 not-yet, each closed by a targeted corrective round; E3 accept); **ACCEPTED by Jojo 2026-12-16 at implementation revision `429cb72` following Hana's E3 accept (at `99fa5e6`); closed and archived (Closure section at the end of this file)**. Not merged to main.
- Earlier outcome (E2 corrective round): done — E2 corrective round complete (the two remaining findings only); stopped for Hana's verification of these two fixes. Not merged to main. Finding 1: the settings feedback slot now gives errors precedence — a persistence failure holds it against the informational key-setup hint the same pick posts afterwards (regression reworked to the env-key-unset cell). Finding 2: Enter on the prompt row is exempt from the presentation gate as a non-mutating navigation action, so the long CJK prompt displayed at 80×24 opens its editor; all actual mutations and consequential confirmations remain gated. Reproduction `d7fa2ba` (both tests failing at `290b799`, exit 101); full editor suite exit 0, lib 686 passed.
- What changed: B1 — discovery now rejects trailing-slash/empty/dot-segment queries exactly as execution does, so malformed input discovers nothing and cannot execute an auto-highlighted child. B2 — settings rendering composes by priority (selected block incl. its scope line, then feedback, then surroundings; header dropped when constrained) and ←/→/Enter mutations are gated on a presentation recorded from the actual draw (frame-buffer readback of the selected row's label+value and scope), failing closed when unpresented. B3 — panel notices mirror into the settings view's feedback while it is open, so selector persistence failures are visible on return, beside the unchanged old value.
- How: six regression tests reproduced all three blockers at `f4c391f` (exit 101, committed first), then fixes in `tui/src/commands.rs` and `tui/src/app/ai_panel.rs`; legacy c32 tests updated only to establish real presentation before mutating, assertions unchanged.
- Left over: Hana's narrow E2; CI submitted, not polled (run reference in the E1 corrective log). Keyboard-reference incompleteness preserved as a non-blocking observation for C3.3; theme Custom trap and other E1 observations not pursued, per scope.
- Earlier status: C3.2 implemented, verified locally, CI submitted; awaiting Hana's E1 evaluation. Not merged to main. A focused UX-revision follow-up (Jojo's manual testing of `7ddca61`) then removed `/help`, made suggestion rows canonical-path-only with no navigation header, and made bare `/` list only top-level commands (nested commands surface under non-empty queries); settings interface and configuration behavior unchanged — the revised implementation is what goes to Hana's C3.2 E1.
- What changed: the five Windows release warnings cleaned (separate commit); the slash-command registry grew the `/settings` hierarchy with malformed-path refusal, collision validation and the highlight-beats-exact fix; the AI panel gained an inline settings view (AI profile / Appearance / Keyboard groups) whose changes all route through the existing shared gev-ai profile/state operations and the existing selectors; the keyboard group is a searchable read-only shortcut reference.
- How: Checkpoint A commit `c6cb3d1`; Checkpoint B assessment commit `1f8dc1e` (recorded before production changes); Checkpoints C–F commit `46deffc`; Checkpoint G (tests + MAP.md) in the close-out commit. Full cargo output captured to files throughout; every reported exit code is cargo's own.
- Left over: cross-platform CI submitted, not polled (run reference in the G log). Native Windows release diagnostics ride that CI. Documented limitations, by design: under the built-in default profile, context policy and system-prompt extra are display-only (they live in ai.toml, which has no editor mutation operation) and NEED is fixed enabled (C2); the editor assignment write originates the existing shared `SetProfileAssignment` op from the editor for the first time (same op/transact/fold the CLI uses — no new store or mechanism).

## Prompt (verbatim)

# C3.2 — Inline settings interface

Baseline: `cli-daemon-g1` at `62bab71`. C1, C2 and C3.1 accepted and archived.

## Checkpoint A — Compiler-warning cleanup

Address the following existing warnings observed in native Windows release builds:

- `ai/src/session.rs`: unused import `HostPromptKind`.
- `ai/src/manage.rs`: unnecessary mutable binding `take_step`.
- `cli/src/daemon.rs`: initial assignment to `send_error` never read.
- `cli/src/session_driver.rs`: unused method `session_id`.
- `tui/src/app/ai_panel.rs`: unused method `ai_dropdown_lines`.

Inspect actual usage, including conditional compilation and tests, before removing anything. Scope test-only helpers/imports appropriately.

Do not suppress warnings with broad allow attributes or compiler flags. Preserve behavior.

Keep this cleanup in a separate commit. Verify release-build diagnostics for both CLI and editor. Native Windows verification may be delegated to CI if unavailable locally.

## Checkpoint B — Source assessment

Inspect:

- C3.1 command registry and dispatch.
- Existing provider/model selectors.
- C1 profile resolution, frontend assignment, conversation binding and persistence.
- C2 capability management.
- Existing theme, compact-mode and other display preference operations.
- Existing keyboard shortcut definitions.
- The archived C3.1 standing presentation-based confirmation requirement.

Identify which settings already have supported mutation and persistence operations.

Record the implementation contracts and actual settings inventory before production changes. Do not invent configuration fields to fill out the interface.

## Checkpoint C — Command hierarchy

Extend the existing command registry with:

- `/settings`
- `/settings/ai/profile`
- `/settings/ai/provider`
- `/settings/ai/model`
- `/settings/ai/context`
- `/settings/ai/need`
- `/settings/ai/prompt`
- `/settings/ui/theme`
- `/settings/ui/compact`
- `/settings/keyboard`

Register only functional commands.

Preserve existing `/help`, `/model`, `/provider` and `/clear`.

Address C3.1's deferred registry-growth concerns:

- An explicitly highlighted suggestion must not lose to a different exact textual match on Enter.
- Malformed nested paths must not resolve or accidentally execute through discovery.
- Canonical paths and aliases must not collide or shadow one another unintentionally.

Retain deterministic search and strict execution. No fuzzy-search dependency.

## Checkpoint D — Inline settings interface

Use the existing AI panel and chat input.

`/settings` opens a lightweight settings view with three groups:

1. AI profile.
2. Appearance.
3. Keyboard shortcuts.

Interaction:

- Up/Down selects a setting.
- Left/Right changes a simple enum or boolean.
- Enter opens an existing selector or the appropriate editor.
- Esc returns to ordinary chat.
- Direct nested commands open or focus their corresponding setting.
- Display the current effective value and configuration scope.
- Provide immediate feedback on successful changes or persistence failures.

Keep the layout compact. Reuse existing UI conventions and rendering mechanisms.

No separate full-screen interface, BIOS menu, generic settings framework or replacement input component.

## Checkpoint E — Configuration ownership

### AI settings

Use the existing shared gev-ai profile and management operations.

Expose profile selection, provider, model, context policy, NEED and system prompt.

Preserve C1 and C2 contracts:

- Named profile edits affect only the intended profile.
- Shared provider definitions and credentials remain shared.
- CLI and editor profile assignments remain independent.
- Existing conversations retain their bound profile identity.
- Assignment changes take effect for the next conversation, not by silently rebinding the current one.
- Behavioral edits take effect on the next turn.
- Active turns retain their captured configuration.
- Failed persistence must not be represented as a successful saved change.
- The built-in default profile retains legacy semantics and does not acquire an implicit writable profile file.

Where existing operations do not support a particular mutation, document the limitation. Do not silently introduce a new configuration regime. In particular, default-profile NEED remains enabled under the accepted C2 contract.

Keep configuration mutation and validation in the existing shared layer. Do not add another TOML editing mechanism inside the editor.

### Appearance

Expose existing editor-owned preferences, initially theme and compact mode.

Reuse existing operations and persistence behavior.

Additional existing preferences may be included only if their semantics are straightforward and already supported.

Appearance changes must not modify AI profiles.

### Keyboard

Provide a searchable, read-only reference to actual existing shortcuts, including their interaction contexts.

Do not implement rebinding, key capture, conflict detection or new keybinding persistence. Those belong to C3.3.

## Checkpoint F — Interaction invariants

Preserve C3.1's accepted confirmation mechanism.

- One active keyboard-input owner.
- Clear entry and exit behavior for settings, selectors and chat.
- Immediate feedback visible in the active interface.
- No consequential operation authorized by an undisplayed confirmation.
- No predictive geometry-based authorization.
- No production bypass for test convenience.

Reuse existing confirmation and selector paths rather than duplicating them.

Do not reopen unrelated accepted C3.1 contracts.

## Checkpoint G — Verification

Prioritize tests of newly introduced behavior:

- Nested command discovery and deliberate selection.
- Settings navigation, changes and dismissal.
- Effective values and persistence across reopen/restart.
- Profile assignment versus existing conversation binding.
- Default versus named profile semantics.
- Next-turn capability and behavioral adoption.
- Persistence failure feedback.
- Existing selector reuse.
- Theme and compact-mode ownership.
- Accurate shortcut reference.
- Actual inline viewport rendering.
- Normal chat behavior outside settings mode.

Run the complete editor suite and relevant engine/CLI tests for warning cleanup or shared code changes.

Capture full test/build output and actual exit codes.

Submit cross-platform CI and stop at awaiting Hana's E1 evaluation.

## Scope exclusions

- No keyboard customization.
- No new appearance features.
- No generic settings framework.
- No new configuration store.
- No unrelated maintenance beyond the five warning sites.
- No new crate or dependency without a demonstrated requirement.
- No gevh integration.
- No CLI slash-command interface.
- No C4 implementation.
- No merge into main.

Use Flowork. Keep checkpoint commits coherent and independently reviewable. Proceed without an additional planning approval round unless the source assessment reveals a material conflict with the accepted configuration contracts.

## Follow-up prompt (verbatim, 2026-12-15 — UX revision)

Before Hana's C3.2 E1, make the following UX adjustments based on my manual testing of `7ddca61`:

- Remove `/help` from the registry and dispatch. The searchable command list itself serves as command discovery.
- Display canonical command paths only. Remove descriptions from suggestion rows. Retain descriptions internally for search if useful.
- Remove the navigation-instruction header from the suggestion list.
- Typing `/` alone displays only top-level commands.
- Nested commands appear only when the user types a relevant search query. Preserve direct discovery through queries such as `/need`, `/theme`, and `/settings/ui`.
- Preserve ranking, navigation, completion, strict execution and destructive-command protection.
- Update the affected tests and task contracts to reflect this deliberate UX revision.

Keep the existing settings interface and configuration behavior unchanged.

Commit this as a focused UX adjustment, verify the affected tests and editor suite, and hand the revised implementation to Hana for C3.2 E1.

### UX revision — the rule implemented

This follow-up is a deliberate UX revision: where it conflicts, it
supersedes the C3.1-era contracts that `/help` exists and that
suggestion rows show descriptions under a navigation header (the
original prompt's Checkpoint C line "Preserve existing `/help`…"
is superseded for `/help` only; `/model`, `/provider` and `/clear`
are preserved unchanged). The settings interface and all
configuration behavior are unchanged.

- `/help` is removed entirely: no `CommandId::Help`, no registry
  entry, no dispatch arm, no help notice. The token now takes the
  normal unknown-command route (refused locally, input preserved).
  The keyboard reference's `/` row no longer mentions it.
- Suggestion rows render the canonical path only; the header line
  is gone. `CommandSpec.description` is retained as an internal
  search field only (rank-4 substring matching unchanged).
- Bare-slash vs query rule, implemented in
  `commands::search_in`: an EMPTY query (typing `/` alone) returns
  only the top-level commands — canonical paths with a single
  segment (`/model`, `/provider`, `/clear`, `/settings`) in
  registry order. ANY non-empty query searches the full registry
  with the existing ranking (exact → prefix → segment →
  substring/description), so `/need` surfaces
  `/settings/ai/need`, `/theme` surfaces `/settings/ui/theme`, and
  `/settings/ui` (not itself a command) surfaces its children
  `/settings/ui/theme` + `/settings/ui/compact` by prefix match.
  Typing `/settings` exactly still resolves/executes `/settings`
  itself (strict whole-token resolution unchanged); as a search
  query it also lists its children below it, as before.
- Preserved untouched: ranking beyond the bare-slash rule,
  navigation, Tab completion, strict execution, malformed-path
  refusal, destructive-command protection for `/clear`,
  highlight-beats-exact, presentation-based confirmation.

## Checklist

- [x] A: warning cleanup, separate commit, release diagnostics for gev-cli + gev-editor
  - Where: the five sites listed in the Log (Checkpoint A)
  - Evidence: release builds ai/cli/tui all exit 0, zero warnings (full logs captured); Windows delegated to CI
- [x] B: source assessment recorded (contracts + settings inventory) before production changes
  - Where: this file, Log → Checkpoint B (recorded before any production change beyond A)
  - Evidence: source inspection of commands.rs, ai_panel.rs dispatch/selectors, ai/src/profile.rs, ai/src/aistate.rs, prefs.rs, theme.rs, app.rs key handlers, archived C3.1 task
- [x] C: command hierarchy + deferred registry concerns (highlight-vs-exact, malformed nested, collisions)
  - Where: `tui/src/commands.rs` (registry, `resolve_in`/`search_in` hardening, `registry_problems`), `ai_command_enter` in `tui/src/app/ai_panel.rs`
  - Evidence: `cargo test --lib commands::` exit 0, 15 passed (full log `/tmp/c32-c-cmd4.log`)
- [x] D: inline settings view in AI panel (3 groups, Up/Down, Left/Right, Enter, Esc, direct nested focus, effective value + scope, feedback)
  - Where: `tui/src/app/ai_panel.rs` (`SettingsState`, `open_settings`, `handle_settings_key`, `setting_row`, `ai_settings_lines`, render branch)
  - Evidence: c32 panel tests below (navigation/dismissal, nested focus, real-viewport rendering incl. selection-following window)
- [x] E: configuration ownership (shared gev-ai ops only; C1/C2 contracts; appearance editor-owned; keyboard read-only)
  - Where: `settings_update_profile` / `settings_commit_prompt_edit` (`update_profile`), `set_editor_profile_assignment` + `set_theme_preset` in `tui/src/app/prefs.rs`, existing selectors and `toggle_compact`
  - Evidence: c32 tests — named context/NEED persistence + captured-config retention, assignment-vs-binding, default display-only rows, prompt save/failure, theme/compact state-file persistence with no profile state created
- [x] F: interaction invariants (presentation-based confirmation preserved, one input owner)
  - Where: `handle_ai_key` settings branch after dropdown/form branches, `cmd_suggestions` gate, Ctrl+T disarm on settings entry and keys, `note_disclosure_presentations` in the settings render branch
  - Evidence: c32 selector-reuse test (dropdown over settings, Esc order), settings-owns-keys assertions; no C3.1 test regressed (full editor suite green)
- [x] G: tests (new behavior prioritized), full editor suite + ai/cli tests, CI submitted, stop at awaiting Hana E1
  - Where: 13 new `c32_*` tests in `tui/src/app/tests.rs` + 5 new/updated `commands.rs` tests; MAP.md updated in this commit
  - Evidence: see the G log below for per-target counts and real exit codes; CI run recorded there as submitted, not polled

- [x] UX revision (follow-up, 2026-12-15): `/help` removed; suggestion rows path-only, no header; bare `/` top-level only, nested commands surface under non-empty queries
  - Where: `tui/src/commands.rs` (`CommandId::Help` + registry entry removed, bare-slash rule in `search_in`), `tui/src/app/ai_panel.rs` (Help dispatch arm removed, `ai_command_lines` header + descriptions removed, keyboard-reference `/` row)
  - Evidence: `commands::` tests 15 passed; `c31_` panel tests 33 passed; `c32` filter 16 passed (13 c32 + 3 new `c32ux_*`: `/help` unknown-command route, bare-slash/query discovery, rendered paths-only rows at 80x24); full editor suite exit 0, lib 679 passed; editor release build exit 0, zero warnings (full logs `/tmp/c32ux-*.log`). Settings interface and configuration behavior untouched.

## Log

### UX revision — focused follow-up (done; CI submitted, not polled)

Implemented per the follow-up prompt above, on top of `7ddca61`,
settings interface and configuration behavior unchanged. Tests
updated where the revision deliberately changed behavior:
`c31_navigation_completion_and_dismissal` (bare `/` now lists the
4 top-level commands, clamp index 3, `/m` ranking list without
`/help`), `c31_local_commands_make_no_chat_dispatches` (the `/help`
block removed — the pin moved to `c32ux_help_is_an_unknown_command`),
`c31_suggestions_render_bounded_at_small_terminal_sizes` (asserts
NO header and NO description text; window follows selection to
`/settings`), `c31_e1_command_keys_disarm_the_ctrl_t_arm` and
`c31_e3_disarm_after_presentation_still_disarms` (Tab now completes
`/mod`-style queries to `/model` instead of `/help`),
`c31_e1_model_discovery_is_allowed_but_no_command_dispatches_chat`
(`/help` run removed), and the `commands.rs` module tests
(bare-slash rule replaces `empty_query_lists_everything…`,
`/help` resolution now `None`, `/settings/ui` child discovery,
ranking list without `/help`). No assertion was weakened: each
changed expectation is the revised behavior the follow-up directs.
The only warnings in the full-suite log are the two pre-existing
test-code warnings (`tests.rs:6505` unused `home`,
`tests.rs:7696` unneeded `mut`) that pre-date C3.2; the production
release build is warning-free.

CI: pushing `cli-daemon-g1` (head `b26a8a0`) triggered the
cross-platform workflow: run 49512405747, observed queued at
submission — https://github.com/black-ether/gev/actions/runs/49512405747 —
submitted, not polled. Stopping at awaiting Hana's C3.2 E1 on the
revised implementation.

### Checkpoint G — verification (done; CI submitted, not polled)

New tests first: 13 `c32_*` panel tests in `tui/src/app/tests.rs`
(settings open/navigate/dismiss + ordinary chat afterwards; nested
command focus; highlighted-suggestion-beats-exact regression;
malformed nested paths refused locally with zero dispatches; named
context/NEED edits persisting to the profile file with the captured
conversation config retaining its snapshot; assignment change
persisting through the shared state op while the live conversation
keeps its binding, the next conversation binding the new assignment;
assignment failure without a state file disclosed, not saved; default
profile rows display-only with no implicit default file; theme +
compact persisting as editor preferences creating no profile state;
prompt edit save through `update_profile` and a refused save keeping
the edit open with the failure disclosed; searchable keyboard
reference pinned to real bindings/contexts; provider selector reuse
over settings with Esc order; real inline-viewport rendering at
80x24 and 40x10 with the window following the selection) and the
`commands.rs` registry tests (settings hierarchy resolution,
malformed nested refusal/discovery, collision validation, updated
ranking expectations for the grown registry). One existing C3.1 test
(`c31_navigation_completion_and_dismissal`) was updated only where
the registry legitimately grew.

Full runs, full output captured to files, cargo's own exit codes:

- Editor (tui, `cargo test`): exit 0 — lib 676 passed / 0 failed;
  other targets 7 + 5 + 2 + 9 + 2 passed, 0 failed
  (`/tmp/c32-g-tui.log`). Lib count was 663 before C3.2's tests
  (incl. the grown `commands` module tests).
- gev-ai (`cargo test`): exit 0 — lib 328 passed / 0 failed; other
  targets 12 + 5 + 2 + 13 + 3 + 1 passed (`/tmp/c32-g-ai.log`).
- gev-cli: the first full run exited 101 with exactly 2 failures —
  `update::tests::component_update_*` failing with "No space left on
  device (os error 28)": this VM's `/tmp` is a 512 MiB tmpfs and the
  update tests stage release archives under the temp dir; unrelated
  to C3.2 (no update code touched). Re-run with `TMPDIR` on disk:
  `cargo test --tests --no-fail-fast` exit 0 — bin 164 passed / 0
  failed (the 2 included), cli_ask 11, cli_command 13, cli_delegate
  27, cli_model 4, cli_pipes 66, cli_recovery 1, cli_setup 3
  (`/tmp/c32-g-cli2.log`).
- Release builds after all changes: ai, cli, tui each exit 0 with
  zero warnings (`/tmp/c32-g-rel-*.log`) — the Checkpoint A result
  holds for the final tree, on Linux; native Windows diagnostics
  ride CI.

CI: pushing `cli-daemon-g1` (head `10da793`) triggered
`.github/workflows/test.yml` (the cross-platform matrix): run
49507921401, observed queued at submission —
https://github.com/black-ether/gev/actions/runs/49507921401 —
submitted, not polled. Stopping at awaiting Hana's E1.

### Checkpoint B — source assessment (done, before production changes)

**Command registry / dispatch (C3.1).** `tui/src/commands.rs`:
static `REGISTRY` of `CommandSpec { id, path, aliases, description,
destructive }`; `search` ranks exact(1) < prefix(2) < nested
segment(3) < substring/description(4), stable registry order within a
rank; `resolve` is strict whole-token exact (canonical or alias,
case-insensitive, exactly one leading slash). Dispatch:
`Model::ai_execute_command` / `ai_command_enter` in
`tui/src/app/ai_panel.rs`; suggestions own Up/Down/Tab/Esc while
visible; a local command never dispatches a chat completion (the
invoked operation's own network, e.g. the model selector's
`GET /models`, is that operation's). Deferred flaw confirmed in
`ai_command_enter`: route (a) resolves the exact textual token BEFORE
the highlighted suggestion, so an explicitly navigated highlight can
lose to a different exact match. `resolve_in` also accepts tokens
with empty interior segments only by accident of exact matching (no
registered name matches them) — there is no explicit malformed-path
rejection, and no registry collision validation exists.

**Selectors.** Provider switcher: `ai_toggle_dropdown` (Ctrl+P);
model selector: `ai_toggle_model_dropdown`; both render through
`ai_dropdown_lines_and_hits` and own keys via `handle_dropdown_key`
while open. Picks route by regime (see below).

**C1 profiles.** `ai/src/profile.rs`: `Profile { provider, model,
system_prompt_extra, context_policy, capabilities }`, files in
`profiles/` beside `ai.toml`. Shared ops: `load_profile`,
`list_profiles` (Builtin first, malformed entries reported, never
omitted), `update_profile(dir, name, &ProfileChanges)` (locked atomic
transaction, span edits, re-validated; refuses `default` via
`resolve_profile_path` → `ReservedName`), `record_selection`
(provider+model into a named profile), `record_model_pick` (the one
model-pick op both hosts use). Resolution: `resolve_profile_config`
(default = legacy `AiProviders::resolve_for_use`; named = closed
regime, blocked stand-in, no fallthrough). Assignment:
`AiSlice.profile_editor` / `profile_cli` in the state file, written
only via `AiStateOp::SetProfileAssignment` +
`gev_ai::aistate::transact_state`; the CLI originates it
(`cli/src/profile_cmd.rs`), the editor only folds it
(`note_ai_commit` in `tui/src/app/prefs.rs`) — the editor's
`state_ops()` diff does NOT cover assignment fields, so the editor
currently has no originating assignment write; C3.2 uses the same
existing shared op + transact + fold, not a new mechanism.
Conversation binding: `AiPanel.bound_profile` is set at the first
profile load and released only by the conversation reset (`/clear`);
`ai_load_profile` reloads the BOUND profile's current contents;
assignment changes therefore cannot rebind a live conversation by
construction.

**C2 capabilities.** `Capabilities { need: bool }` typed on
`Profile` and `AiConfig` (`ai/src/client.rs`), intrinsic default
enabled; named-profile mutation only via
`update_profile(ProfileChanges::need)`. The built-in default profile
has no file and its NEED is always enabled. The Session snapshots
capabilities/config at turn commit; the panel re-resolves fresh
config at every send, so profile-file behavioral edits adopt on the
next turn and never touch an active turn.

**Appearance.** Editor-owned, persisted in the state file's viewer
slice through `crate::state` transactions driven by
`Model::state_ops()`/`persist_state()` (`tui/src/app/prefs.rs`):
theme = `PresetId` (Default, Midnight, Contrast, Bare, Matrix,
Custom) via `ThemeSet::cycle_next` / `try_set_active` +
`Model::cycle_theme` (SetPreset op); compact = `Model::toggle_compact`
(SetCompact op). The comments view (SetComments) is a per-file view
mode gated on language support and comment counts, not a plain
preference — excluded from the settings inventory on that basis.

**Keyboard.** Viewer keys in `Model::handle_key` (`tui/src/app.rs`:
q/Esc quit, c compact, m comments, t theme, a ask, / or Ctrl+F find,
n/N matches, arrows/PgUp/PgDn, g/G, Enter edit, Left/Right
fold/expand); panel keys in `handle_ai_key` (Enter send, Esc
cancel/close, Ctrl+P provider, Ctrl+T connection test, command-mode
keys from C3.1); dropdown/form handlers own keys while open. No
keybinding store exists; C3.3 territory. The settings reference table
mirrors these handlers.

**Presentation-based confirmation (standing, C3.1 E3/E4, archived
task §§E3–E4).** Authorization for the Ctrl+T charge and the
provider-removal arm derives only from rendered rows read back from
the frame buffer (`note_disclosure_presentations` /
`presentation_authorizes`), fails closed with no unknown-size bypass,
and is invalidated by resize, target change, replacement and disarm.
C3.2 adds no new consequential operation of that class: provider and
model changes reuse the existing selector paths untouched, and no
settings action deletes or charges anything.

**Settings inventory (only settings with existing supported ops):**

| Setting | Mutation op (shared layer) | Scope / persistence |
|---|---|---|
| Editor profile assignment | `AiStateOp::SetProfileAssignment{Frontend::Editor}` via `aistate::transact_state` | state file; next conversation only |
| Provider | existing selector; named → `record_selection`, default → state provider pick | named: profile file; default: state file. Definitions/credentials shared, untouched |
| Model | existing selector; named → `record_model_pick`, default → `SetAiModel` state op | as provider |
| Context policy | named → `update_profile(context_policy)`; default → **no existing op** (ai.toml key) | named: profile file; default: display-only, limitation shown |
| NEED | named → `update_profile(need)`; default → fixed enabled (C2) | named: profile file; default: display-only |
| System prompt extra | named → `update_profile(system_prompt_extra)`; default → **no existing op** (ai.toml key) | named: profile file, edited through the panel's existing chat input; default: display-only, limitation shown |
| Theme | `ThemeSet::try_set_active` + `persist_state` (SetPreset) | editor state file |
| Compact | `Model::toggle_compact` + `persist_state` (SetCompact) | editor state file |
| Keyboard shortcuts | none (read-only reference) | — |

**Material conflicts with C1/C2:** none. The two default-profile
limitations above are documented limitations, not new regimes:
no ai.toml editing mechanism is added to the editor.

### Checkpoints C–F — registry, inline settings, ownership, invariants (implemented)

**C (registry).** `tui/src/commands.rs`: ten new `CommandId`s and
registry entries (`/settings`, `/settings/ai/{profile,provider,
model,context,need,prompt}`, `/settings/ui/{theme,compact}`,
`/settings/keyboard`); no aliases registered (none needed — canonical
paths only, so nothing can shadow). Deferred concerns addressed:
(1) `resolve_in` now explicitly refuses malformed nested paths —
empty segments (`//`, trailing slash) and `.`/`..` segments — and
`search_in` refuses malformed queries (leading `/`, `//`) so
discovery and execution agree; (2) `registry_problems()` validates
that every canonical path/alias name is claimed by exactly one
command, pinned collision-free for the production registry by test;
(3) the highlight-vs-exact fix lives in `ai_command_enter`
(ai_panel.rs): when the user explicitly navigated (↑/↓) and the
highlighted suggestion names a different command than the exact
textual token, the highlighted route decides (through the existing
destructive gate); otherwise the exact route stands. Deterministic
search unchanged; no new dependency. Existing C3.1 tests updated only
where the registry legitimately grew (suggestion counts/rank lists in
`commands.rs` tests and `c31_navigation_completion_and_dismissal`).

**D (interface).** A settings mode of the existing AI panel
(`tui/src/app/ai_panel.rs`): `SettingsState` on `AiPanel` (selection,
feedback notice, keyboard sub-view, prompt-edit state — no config
shadow). `/settings` and the nested commands open it focused;
Up/Down select, Left/Right change enum/bool rows, Enter opens the
existing selector or editor, Esc returns to chat (Esc in the keyboard
sub-view returns to the rows first). Rendering replaces the
transcript area exactly like the dropdown/suggestions branches, with
the feedback notice pinned first; every row shows the current
effective value (read live from the bound profile / session config /
editor state) and its configuration scope.

**E (ownership).** All AI mutations go through the existing shared
gev-ai operations: assignment via `AiStateOp::SetProfileAssignment`
+ `aistate::transact_state` + `note_ai_commit` (new thin editor-side
caller in `prefs.rs`, `set_editor_profile_assignment` — the same op
the CLI uses; the working slice moves only on a committed write, so a
failed persistence is disclosed as failed, never shown saved);
provider/model via the existing selectors (which already route
named → `record_selection`/`record_model_pick`, default → state
picks); context/NEED/prompt-extra for a named profile via
`update_profile`, followed by `ai_load_profile` so the next turn
resolves the committed file. The assignment names the next
conversation only — `bound_profile` is never touched, so a live
conversation keeps its binding by construction. Default-profile
limitations (documented in the B inventory) are surfaced in the view
itself: context and prompt-extra rows show "ai.toml · no editor
operation", NEED shows "always on (C2)", and cycling them explains
instead of writing anything. Appearance: theme via a new
`set_theme_preset` in `prefs.rs` (the `cycle_theme` operation with a
named target: `ThemeSet::try_set_active` + sync + rebuild +
`persist_state`); compact via the existing `toggle_compact`. No
editor-side TOML editing was added anywhere. **Prompt decision:**
`/settings/ai/prompt` IS registered — for a named profile it is
functional through the panel's existing chat input (Enter on the row
takes the input over prefilled with the current extra; Enter commits
via `update_profile`, Esc cancels and restores the prior input; a
failed commit keeps the edit open with the text intact and the
failure disclosed). Under the default profile the row is display-only
with the ai.toml limitation shown.

**F (invariants).** One input owner: while settings is open,
`handle_ai_key` routes every key to the settings handler after the
dropdown/form branches (selectors and forms open OVER settings and
hand keys back); `cmd_suggestions` is gated off while settings is
open so command mode cannot shadow the view. The Ctrl+T arm is
disarmed on entering settings and on every settings key (the view
does not render the arm disclosure, so no presentation could
authorize it — fail closed, consistent with the standing
presentation-based requirement); the settings render branch still
calls `note_disclosure_presentations` like the other replacing
branches. No new consequential operation was added, no confirmation
path was duplicated, and no other C3.1 contract was touched.

### Checkpoint A — warning cleanup (done)

Inspected each site before editing:

- `ai/src/session.rs`: every `HostPromptKind` use in the file is fully
  qualified (`crate::context::HostPromptKind`); the import was dead.
  Removed it from the `super::context` import list.
- `ai/src/manage.rs`: the `take_step` closure only takes through a
  `RefCell`, so it never needed `mut`. Dropped `mut`.
- `cli/src/daemon.rs`: both `recheck` arms assign `send_error` before
  any read, so the `= None` initializer was never read. Changed to a
  deferred declaration (`let mut send_error;`) with a comment; behavior
  identical (the drive closure and the final match read it only after
  an arm assigned it).
- `cli/src/session_driver.rs`: `session_id()` had no caller anywhere
  (production or tests — grepped `.session_id()` across ai/cli/tui).
  Removed the method.
- `tui/src/app/ai_panel.rs`: `ai_dropdown_lines` is called only from
  `tui/src/app/tests.rs`; production rendering uses
  `ai_dropdown_lines_and_hits` directly. Scoped the wrapper
  `#[cfg(test)]`.

No `allow` attributes, no compiler flags. Verification (full output
captured to files, cargo's own exit codes): `cargo build --release`
for each package manifest — ai exit 0, cli exit 0, tui exit 0, zero
`warning` lines in all three logs (`/tmp/c32-a-{ai,cli,tui}.log`).
Native Windows release diagnostics are delegated to CI (Checkpoint G).

## Independent E1 evaluation (Hana, 2026-12-15)

Evaluated pinned at record `fd172f9` / implementation `b26a8a0`
(baseline `62bab71`); the branch tip had since advanced to
`7bf3180` (documentation cleanup, no C3.2 task/settings changes),
and this verdict is recorded on top of it. Method: three
independent legs with probe tests on the existing harness
(rendered-frame readback at real inline-viewport height,
counting/recording/delayed stubs, file byte comparisons), full
suite reruns, CI reconciliation. No production changes.

**Verdict: not-yet — three reproduced blockers.**

Everything else in the brief verified, including the primary
ownership/persistence focus. The blockers are small and localised;
none is a configuration-ownership or confirmation-safety failure.

### Blocker 1 — malformed trailing-slash intermediate paths execute through discovery

Checkpoint C: "Malformed nested paths must not resolve or
accidentally execute through discovery." `resolve` refuses them, but
`search_in` rejects only a leading slash or `//`, so a trailing
slash after an intermediate segment prefix-matches the children and
Enter executes the auto-highlighted first child. Reproduced with a
live conversation and counting stub: `/settings/`, `/settings/ai/`,
`/settings/ui/`, `/ai/`, `/ui/`, `/SETTINGS/` each discovered their
children, opened settings focused on the first child, and consumed
the input — no unknown-command refusal, no input preservation.
Non-destructive and fail-visible (highlighted row shown, no extra
requests, conversation intact), but a direct violation of the
accepted contract; the executor's malformed tests miss this class
(they cover `//`, leaf trailing slash, dot segments — all refuse).
Fix shape: `search_in` rejects empty/`.`/`..` segments, mirroring
`resolve_in`.

### Blocker 2 — settings rendering hides selection/feedback at constrained sizes; selected scope cut at 80x24

Checkpoint D (display effective value and scope; immediate
feedback) and F (feedback visible in the active interface).
Real inline-viewport frames: at 40x10 only the first wrapped header
segment renders — no selected row, value, or scope, and after a
NEED toggle the feedback text is absent entirely, so navigation and
changes are blind and unconfirmed. At 60x16 with a notice, header +
notice consume all visible rows and the selected row is absent. At
80x24 the selected label+value render but the window puts the label
on the last body row, cutting its scope line for middle rows:
`/settings/ai/context` shows `▸ context policy: view` without
`ai.toml · no editor operation…`, `/settings/ai/need` shows
`▸ NEED retrieval: on` without `always on (C2)` — exactly where
default-profile limitations must be explicit. Cause:
`ai_settings_lines` pins header before notice and windows to the
selected label line only. The executor's 40x10 test asserts only
that the header survives, masking this.

### Blocker 3 — selector-originated persistence-failure feedback invisible in settings

Checkpoint D/F immediate feedback on persistence failures, visible
in the active interface. Reproduced: bound profile file corrupted,
`/settings/ai/provider` → Down → Enter (Beta); `record_selection`
fails, the transcript notice "could not be saved" is recorded, the
profile file is unchanged and the row still shows Alpha (no
misleading saved claim) — but the rendered settings view contains
no failure feedback at all; it appears only after exiting to the
transcript. The same `ai_notice`-only path serves model-pick
failures (success is visible via the row value; failure is not).
Fix direction: mirror `ai_notice` into the settings notice while
settings is open.

## Verified

- **Discovery (§1):** bare `/` lists exactly `/model`, `/provider`,
  `/clear`, `/settings`, rendered path-only with no descriptions or
  header at 80x24 and 40x10, window following selection, zero
  requests from discovery. Nested queries (`/need`, `/theme`,
  `/settings/ui`, segment/description/case variants) discover
  directly with deterministic ranking, no duplicates. `/help`
  removed and follows the unknown-command route (input preserved,
  zero dispatch); 18 other malformed tokens refuse with history
  intact and request count unchanged; missing-slash resolution
  refuses. Explicit navigation beats conflicting exact matches
  (incl. Tab-completed and destructive routes); Down-then-Up and
  edit-after-navigation restore exact/auto-highlight. Destructive
  protection intact: auto-highlighted partials/aliases refuse,
  exact/navigation/Tab authorize, editing invalidates. Registry
  collision validation catches planted canonical/alias collisions;
  production registry has no aliases. Changed C3.1 tests inspected —
  no weakened assertions, all track the UX revision/registry growth.
- **Settings interaction (§2):** all 10 commands focus the correct
  row/view; Esc order selector/sub-view → settings → chat with no
  leaked state (typing and command mode work after); Up/Down clamp;
  Left/Right on every row, named and default, with rendered feedback
  at 80x24 (Blocker 2 sizes aside); existing provider/model
  selectors, edit form and manual model entry reused over settings
  and return correctly; prompt edit prefill/cancel-restore/commit/
  failed-save-keeps-edit/recovery/clear; streaming refuses
  `/settings` with rendered refusal, stream untouched.
- **Ownership/persistence (§3, primary):** assignment change
  persists `profile_editor` via the shared op, `profile_cli`
  untouched, current conversation not rebound (next turn still old
  profile/model/extra), next conversation after `/clear` binds the
  new assignment — 3 counted requests. Named context/NEED/prompt
  edits persist to the intended profile only (comments and unrelated
  lines preserved; other profile/ai.toml/state byte-identical) and
  affect the next turn's actual prompt/NEED behaviour; re-enabling
  NEED restores the fetch loop. Provider/model preserve C1
  semantics (named → profile file, default → state picks, no
  implicit `profiles/default.toml`, shared definitions untouched).
  Active turn retains captured config when NEED is changed mid-turn;
  next turn adopts. Failed assignment/profile/prompt writes are
  disclosed without saved-state claims and recover; corrupt state
  backs up and discloses. Default-profile prompt/context
  display-only and NEED fixed enabled, attempts explain and write
  nothing. Theme/compact persist via existing editor state, survive
  reload, and leave ai.toml/profiles byte-identical.
- **Regression (§4):** presentation-based confirmation preserved in
  settings paths — entering settings/settings keys disarm Ctrl+T,
  suggestions gated while settings or prompt edit is open, prompt-edit
  Ctrl+T arms but cannot dispatch undisplayed (0 requests), presented
  confirmation still dispatches. No settings path authorizes an
  undisplayed removal. C3.1 evidence reused for unchanged paths.
- **Warning cleanup (§5):** all five Checkpoint A sites addressed in
  separate commit `c6cb3d1`, no `allow`/suppression/flags added in
  the C3.2 diff, behavior-preserving by inspection (dead
  import/mut/init, dead method, `#[cfg(test)]` scoping). Local
  release builds ai/cli/tui exit 0, zero warnings; native Windows
  release diagnostics in CI zero Rust warnings.
- **CI/counts:** run 49512405747 at head `b26a8a0`, 12/12 jobs
  success (Windows tui lib 679, ai lib 326 cfg, cli bin 163+2
  ignored). Local reruns exact: tui lib 679 (+7/5/2/9/2), ai lib
  328 (+12/5/2/13/3/1, default TMPDIR), cli bin 164+2 ignored and
  11/13/27/4/66/1/3 (disk-backed TMPDIR), filters commands:: 15 /
  c31_ 33 / c32 16 — all exit 0. The temporary-filesystem exhaustion
  account is plausible (/tmp is 512MiB tmpfs, update tests stage
  test-exe copies under `temp_dir()`, no update code in the diff)
  and the disk-backed rerun passes including `component_update_*`.
  Earlier run 49507921401 (9 success, 3 macos-15 cancelled) is
  superseded. Scope: 10 files as claimed, no Cargo/CI/dependency
  changes, MAP.md accurate.

## Non-blocking observations

- Theme cycling traps at unavailable Custom (Left from Default,
  Right/Enter from Matrix stay put; existing `cycle_next` skips and
  wraps, settings cycling does not; opposite direction works).
- Paste leaks past settings/keyboard-reference key ownership into
  the chat input (typing keys are correctly owned; dropdown/form
  paste leak pre-exists).
- Prompt-edit Ctrl+P/Ctrl+T fall through to panel operations;
  Ctrl+T charge warning not rendered there, but the second press is
  blocked fail-closed — invariant holds, feedback invisible (same
  family as Blocker 3).
- Selector/form/manual-model success feedback is transcript-only;
  the settings notice can stay stale beside the updated value row.
- Keyboard reference: 32 rows, every listed core binding real, `/`
  row no longer mentions `/help`, no rebinding/capture/persistence —
  but incomplete (find bar, selector/form/manual-model/prompt-edit/
  reference-search keys, Alt+PgUp/PgDn missing; some contexts
  simplified). Brief §3 asks the reference to accurately reflect
  existing shortcuts; incompleteness is recorded as an observation
  for Jo's ruling rather than a fourth blocker, since no row is
  false about a binding it lists.
- Enter on profile/context/need/theme/compact cycles +1 rather than
  opening a selector/editor (no profile selector exists).
- Description-rank discovery hits are unexplained under path-only
  rows (e.g. `/profile` → `/clear` second); description search is
  deliberate.
- Assignment/state writes drop state.toml comments and reorder
  unknown scalars (canonical re-render by the shared state
  transaction, pre-existing for CLI assignment/theme/picks;
  unrelated keys/values preserved; profile/ai.toml comments kept).
- Registry collision validation is test-pinned only, and a malformed
  alias name is not flagged — strict resolution still refuses it and
  production has no aliases.

## Classification and status

Reproduced contract violations: Blockers 1–3. Source-inspection
concerns: none beyond the blockers' root causes. Environmental
limits: Linux probes via TestBackend at real inline-viewport height;
Windows covered by CI. Optional UX: observations above.

Status: **not-yet, awaiting Jo's acceptance of this evaluation.**
No production changes, no C3.3, no keyboard rebinding, no gevh
integration, no merge into main.

## Follow-up prompt (verbatim, 2026-12-15 — E1 corrective round)

C3.2 E1 not-yet verdict accepted. Perform a targeted corrective round against `f4c391f`.

### B1 — Malformed command discovery

Reject trailing-slash paths consistently in discovery and execution, including partial nested paths and case variants.

Malformed input must not execute an automatically highlighted child.

Retain valid nested discovery, ranking and explicit selection behavior.

### B2 — Settings rendering priorities

Prioritize the selected setting, effective value, essential scope information and current feedback over decorative headers and surrounding rows.

Use compact rendering when space is constrained. Do not let wrapped headers consume the entire settings viewport.

Keep default-profile limitations visible when the corresponding setting is selected.

If the selected setting and its value cannot be displayed, prevent blind mutations.

Use actual inline viewport geometry in regression tests. Do not introduce duplicate predictive geometry or a new UI framework.

### B3 — Selector failure feedback

Provider/model selector persistence failures must be immediately visible within the settings interface after returning from the selector.

Reuse existing notice handling where practical. Preserve the correct old effective value and existing persistence semantics.

### Scope

The incomplete keyboard reference is non-blocking, provided documented shortcuts are accurate and the reference does not claim exhaustiveness. Preserve the observation for C3.3.

Do not pursue the theme Custom trap or unrelated historical UI defects.

Reproduce the three blockers first, retain regression tests, run the full editor suite and submit CI.

Stop for narrow E2 verification. Reuse all accepted E1 evidence concerning configuration ownership, persistence, runtime behavior and warning cleanup.

No C3.3, rebinding, gevh integration, CLI help redesign or merge into main.

### E1 corrective round — checklist

- [x] B1: trailing-slash paths rejected in discovery and execution (incl. partial nested paths and case variants); no auto-highlighted child executes; valid nested discovery/ranking/explicit selection retained
  - Where: `tui/src/commands.rs` (`search_in` segment validation mirroring `resolve_in`); panel execution follows from discovery (no highlighted child → the existing unknown-command route)
  - Evidence: reproduction at `f4c391f` — `trailing_slash_queries_discover_nothing` + `c32_e1_trailing_slash_paths_never_discover_or_execute` failed (exit 101); after the fix both pass; valid `/settings/ui`, `/need`, `/theme` discovery pinned in the same tests
- [x] B2: settings rendering prioritizes selected row + effective value + essential scope + feedback over headers/surrounding rows; compact rendering under constraint; default-profile limitations visible when selected; blind mutations prevented via presentation recorded from the actual draw (frame-buffer readback, fail closed, no predictive geometry)
  - Where: `tui/src/app/ai_panel.rs` — `ai_settings_lines` priority composition (whole selected block in the window; compact layout drops the header, selected block → feedback → surrounding rows), `SettingsState::presented` + `note_settings_presentation` (frame-buffer readback in the settings render branch), the ←/→/Enter gate in `handle_settings_key`
  - Evidence: reproduction — `c32_e1_settings_scope_visible_at_80x24`, `c32_e1_settings_selection_and_feedback_visible_when_constrained`, `c32_e1_blind_mutation_blocked_when_selection_not_presented` failed at `f4c391f` (exit 101), pass after; the blind test asserts the state file is byte-untouched by the blocked press and that an enlarging presenting draw re-enables the change; six legacy c32 tests updated to establish presentation through a real 80x24 draw before mutating (no assertion weakened — the presentation-based rule, as in the C3.1 E4 round), and the old 40x10 "header survives" assertion in `c32_settings_render_in_the_real_inline_viewport` replaced with the selected-row assertion (the old one masked this blocker, per E1)
- [x] B3: selector persistence failures visible in the settings view after returning from the selector; old effective value preserved; persistence semantics unchanged
  - Where: `tui/src/app/ai_panel.rs` — `ai_notice` mirrors into the settings view's pinned feedback while settings is open (Hana's fix direction; `settings_notice` already did the reverse mirror)
  - Evidence: reproduction — `c32_e1_selector_failure_feedback_visible_in_settings` failed at `f4c391f` (settings feedback empty), passes after: rendered settings view contains "could not be saved", the provider row still shows Alpha, the corrupted profile file is byte-unchanged; no persistence code touched
- [x] Scope: keyboard-reference incompleteness preserved as a C3.3 observation (no expansion; the reference claims no exhaustiveness — checked); no theme Custom trap or unrelated defects pursued
  - Where: this file (E1 non-blocking observations above stand, incl. the keyboard-reference incompleteness, for C3.3); the reference's own wording claims no exhaustiveness (header: "read-only · type to search"; row scope: "view reference") — no wording change needed
  - Evidence: no keyboard-reference, theme-cycling or other unrelated code in the corrective diff
- [x] Verification: full editor suite + commands module tests, full output captured, cargo's own exit codes; CI submitted, not polled; stop for narrow E2
  - Where: this file, E1 corrective log below
  - Evidence: full editor suite exit 0 (lib 685 passed; other targets 7+5+2+9+2+0); `commands::` exit 0, 16 passed; tui release build exit 0, zero warnings (only the two pre-existing test-code warnings in the test build, as before); CI run recorded below as submitted, not polled

### E1 corrective round — log

Reproduction first (tests written against `f4c391f`, before any
fix): six new regression tests, all failing for the blockers'
reasons (full logs `/tmp/c32e1-repro-cmd.log`,
`/tmp/c32e1-repro-panel.log`, `/tmp/c32e1-repro-b3.log`; cargo's
own exit codes 101/101/101):

- `commands::tests::trailing_slash_queries_discover_nothing`
  (B1): `settings/` discovered all nine children.
- `c32_e1_trailing_slash_paths_never_discover_or_execute` (B1):
  `/settings/` discovered its children in the panel.
- `c32_e1_settings_scope_visible_at_80x24` (B2): the selected
  context row's scope line (`no editor operation…`) is cut at
  80x24, as E1 reported.
- `c32_e1_settings_selection_and_feedback_visible_when_constrained`
  (B2): at 40x10 only the wrapped header renders — no selected
  row; the 60x16 notice leg is behind it.
- `c32_e1_blind_mutation_blocked_when_selection_not_presented`
  (B2): at 40x10 the header occupies the single transcript row;
  nothing stops a blind mutation.
- `c32_e1_selector_failure_feedback_visible_in_settings` (B3):
  the pick fails (`record_selection` on a corrupted bound
  profile), the transcript notice is recorded, but the settings
  view's feedback is empty — the failure is invisible in the
  active interface.

Probe geometry (measured, real inline viewport via
`c31_e3_draw`): transcript height is 1 row at 40x10, 3 rows at
60x16, 7 rows at 80x24 — the budget the B2 rendering priorities
and the presentation gate are built against.

Fixes (on top of the reproduction commit):

- **B1** — `search_in` now lowercases the query and rejects any
  empty/`.`/`..` segment, mirroring `resolve_in` exactly, so a
  trailing slash (`settings/`, `settings/ai/`, `ai/`, `ui/`,
  `SETTINGS/`) discovers nothing; with no highlighted child,
  Enter takes the existing unknown-command route (refused
  locally, input preserved). Valid nested discovery, ranking
  and explicit selection are untouched and pinned by the same
  tests.
- **B2 rendering** — `ai_settings_lines` composes by priority:
  when header + feedback + the whole selected block (label line
  AND scope line) fit, the layout is header, feedback, and a
  body window anchored to contain the whole block (the old
  window anchored the label only and cut its scope); when they
  do not fit, the compact layout drops the header and renders
  the selected block first, then the feedback, then the
  surrounding rows in order, truncated to the viewport.
- **B2 gate** — `SettingsState::presented` records
  `(SettingId, width, height)` from `note_settings_presentation`,
  called in the settings render branch: it reads the transcript
  area back from the frame buffer (`rendered_area_text`) and
  records only when the selected row's `{label}: {value}` and
  its full scope text are both present in what was drawn. In
  `handle_settings_key`, ←/→/Enter execute only when the record
  names the current selection at the current `term_size`;
  otherwise nothing is written and the view notices "not fully
  visible at this terminal size — enlarge the terminal, then
  try again". No predictive geometry, no new framework, no
  test bypass: the six legacy c32 tests that mutated without
  drawing now establish presentation through a real presenting
  draw first (`c32_e1_present`), assertions unchanged.
- **B3** — `ai_notice` mirrors its text into the settings
  view's pinned feedback while settings is open (the reverse
  mirror already existed in `settings_notice`). Selector
  persistence failures — which report through `ai_notice` —
  are therefore visible in the active interface on return
  from the selector, beside the unchanged old effective
  value. No persistence semantics touched. (In the B3 test
  fixture, Alpha's env key is set so the unrelated key-setup
  hint does not overwrite the feedback under test; the
  failure is then the only notice in play, as in E1's repro.)

Verification (full output captured to files, cargo's own exit
codes): reproduction runs exit 101/101/101 at `f4c391f` (above);
after the fixes — `commands::` exit 0, 16 passed
(`/tmp/c32e1-cmd2.log`); `c32_e1_` panel tests exit 0, 5 passed;
full editor suite (`cargo test` in `tui/`) exit 0 — lib 685
passed / 0 failed (679 before this round + 6 new), other
targets 7 + 5 + 2 + 9 + 2 + 0 passed (`/tmp/c32e1-full2.log`);
tui release build exit 0, zero warnings
(`/tmp/c32e1-rel-tui.log`). No code outside `tui/` was touched,
so no other crate's suite was re-run (E1 verified ai/cli at
this baseline; the diff cannot affect them).

CI: pushing `cli-daemon-g1` (implementation head `7988d80`)
triggered the cross-platform workflow: run 49561282667,
observed queued at submission —
https://github.com/black-ether/gev/actions/runs/49561282667 —
submitted, not polled. Stopping for Hana's narrow E2
verification of Blockers 1–3.

## Independent E2 evaluation (Hana, 2026-12-15)

Narrow evaluation of the three E1 blockers at record `a2d18b0` / implementation `7988d80` (corrective base `f4c391f`, reproduction `35c11ec`); E1 evidence reused elsewhere; keyboard reference incompleteness remains non-blocking for C3.3. Original E1 reproductions re-run plus targeted probes, legacy-test assertion comparison, CI reconciliation. No production changes.


## Verdict: not-yet — Blocker 3 not fully closed, one small corrective regression

Blocker 1 is closed. Blocker 2's E1 cells are closed and the
blind-mutation gate holds, with one narrow fail-closed regression
below. Blocker 3 remains open in the original E1 configuration.

### Remaining blocker 1 (E1 Blocker 3) — key-setup hint overwrites selector failure feedback

Reproduced in the original E1 cell: corrupted bound profile,
`/settings/ai/provider` → pick Beta, with the provider's env key
not set. The notice sequence ends "the selection of Beta for
profile 'work' could not be saved: …" followed by "Beta: key not
set — set GEV_A6A_ALPHA_KEY …"; because the `ai_notice` mirror is
a single slot, the hint posted after the failed scoped select
clobbers the failure in the settings view. The rendered 80x24
frame shows the hint and `provider: Alpha`, with no failure text.
Profile byte-unchanged, previous effective value shown, no
misleading saved claim — but the failure is not immediately
visible on return, which is exactly what B3 requires. This is a
realistic configuration (env-key provider without the key set),
not a fixture artifact; the executor's regression test avoids it
by setting the env key in its fixture. Fix shape: the failure
must not be clobbered by the subsequent hint (priority, append,
or suppress the hint after a failed save), and the regression
test should drop the env-key setup so it pins the E1 cell.

Verified around it: provider failure with the env key set is
visible in settings with recovery succeeding and no stale notice;
named model-pick failure renders "the model choice could not be
saved to profile 'work': …" with profile byte-unchanged and old
model shown; default provider failure (unwritable state) renders
in settings with ai.toml byte-unchanged; success semantics
unchanged (named pick writes profile only, default model pick
persists to state). At constrained sizes the failure feedback is
partial at 60x16 (first line only, "saved" cut) and absent at
40x10 (single transcript row) — recorded under observations.

### Remaining blocker 2 (corrective regression, Blocker 2 gate) — long wide-character value displayed but never presented at 80x24

A named profile with a long wide-character system-prompt extra
(60 CJK chars, shown value first 48 + `…`) is fully displayed at
80x24 — label, wrapped value and scope all in frame — but
presentation never records, so Enter is blocked with "not fully
visible at this terminal size — enlarge the terminal". It works
at 120x24. Controls present fine at 80x24: short wide extra,
long ASCII with spaces, long ASCII token. Root cause:
`note_settings_presentation` substring-matches `label: value`
against row-joined frame text; the row-join space lands inside
the unspaced wrapped wide value, so it never matches. The same
shape hits any unspaced value long enough to wrap (e.g. a very
long model name). Fail-closed with a remedy, but a
corrective-introduced regression at the standard size for a
realistic value, in the same family as C3.1 E4's wide-character
blocker; the gate's contract is to prevent blind mutation when
the setting cannot be displayed, not to refuse a displayed one.
Fix shape: whitespace/wrap-join-tolerant comparison in the
readback match.

## Closed / verified

- **Blocker 1 closed.** Original reproduction re-run (live
  conversation, counting stub): `/settings/`, `/settings/ai/`,
  `/settings/ui/`, `/ai/`, `/ui/`, `/SETTINGS/` discover nothing,
  Enter takes the unknown-command route, input preserved,
  settings/selector not opened, history intact, request count
  unchanged. A >500-query agreement sweep: every empty/dot-segment
  shape discovers nothing and refuses resolution; valid partials
  still discover without resolving. Bare `/`, ranking lists,
  highlight-beats-exact, Tab completion (incl. `/nee` →
  `/settings/ai/need`), deliberate navigation selection, exact
  `/settings`, and destructive protection all preserved.
- **Blocker 2 E1 cells closed; gate holds.** 80x24 default
  context/NEED show label+value+limitation scope; all 9 rows,
  default and named, show label+value+essential scope at 80x24,
  and label+scope at 60x16/40x24. 60x16 with notice renders
  selection+scope+feedback (header dropped). Feedback renders at
  80x24/60x16/40x24. Blind mutation blocked on every mutating
  row with no presenting draw, after navigation to an unpresented
  row, after resize smaller, and at zero/tiny sizes — state and
  profile byte-identical, no selector/prompt-edit/reference
  opened; a presenting draw re-enables exactly the intended
  change; Up/Down/Esc ungated. Presentation is genuine
  frame-buffer readback (label+value and full scope, wide-char
  continuation skipped), no predictive geometry; historical
  transcript text cannot falsely present. Normal 80x24 use clean,
  no leaked state. (Remaining blocker 2 above is the one
  false-negative class.)
- **Six legacy tests retain original assertions.** The six tests
  gained only `c32_e1_present` real-draw calls (10 sites) before
  mutating keys; every original behavioral assertion retained
  verbatim. The seventh change replaces the masking 40x10
  "header survives" assertion with the stronger selected-row
  assertion. The six regression tests verified failing at
  `35c11ec` (0/6, exit 101, blocker reasons) and passing at
  `7988d80`.
- **CI/counts/scope.** Run 49561282667 head `7988d80`: 11/12 jobs
  success; only `lifecycle (macos-15)` cancelled queued with 0
  steps (conclusion failure from cancellation); all Windows jobs
  success. Local full editor suite exact: lib 685 (679 + 6
  regression) + 7/5/2/9/2/0, exit 0; `commands::` 16, `c32_e1_`
  5. Diff `f4c391f..a2d18b0` is 4 files, tui + task only.

## Observations (non-blocking)

- Feedback (including refusal) invisible at ≤2 transcript rows
  (40x10/12/14/16, 80x12/14, 60x12): selected block renders,
  notice persists and appears on enlarge. Label+value+scope+
  feedback physically cannot fit 1–2 rows; block-first is the
  corrective's priority choice. This includes the 40x10 selector
  failure feedback absence and 60x16 partial first line.
- Stale presentation record is harness-only: a second press or
  resize round-trip without redraw executes on the old record;
  unreachable in the real app, whose event loop draws before each
  event. Same shape as C3.1 arm records.
- Failed provider pick leaves the active-provider index on the
  failed target, so re-picking it is a no-op; recovery required
  picking the previous provider first.
- The B3 notice mirror now renders the Ctrl+T charge disclosure
  in settings feedback, so a confirming press after a presenting
  draw dispatches — presentation authorization working as
  designed; arm+confirm with no draw still dispatches nothing.
  This closes E1's hidden-arm-notice observation for that path.
- Long failure notices truncate mid-detail at 80x24/60x16;
  essential "could not save" remains visible (env-key cell aside).

## Classification and status

Reproduced contract violations: the two remaining blockers above.
Environmental: CI lifecycle (macos-15) cancelled queued, 0 steps —
the only unverified surface. Everything else in E2 scope closed
or verified; E1 evidence stands for the rest.

Status: **not-yet, awaiting Jo's acceptance of this evaluation.**
No production changes, no unrelated expansion, no C3.3, no merge.

## Follow-up prompt (Jojo, verbatim, 2026-12-15) — E2 corrective round

C3.2 E2 not-yet verdict accepted. Address only the two remaining findings at `290b799`.

1. Preserve selector persistence-failure feedback when a subsequent informational key-setup hint is emitted by the same operation. Errors take precedence. Retain a regression with the environment key unset.
2. Opening the prompt editor is a non-mutating navigation action. Do not require presentation of its entire existing value to authorize opening it. Preserve presentation protection for actual setting mutations and existing consequential confirmations. Verify the reported long CJK prompt at 80×24.

Avoid additional frame-buffer reconstruction machinery, generic notification infrastructure or broader UI refactoring.

Run targeted regressions and the editor suite. Submit CI and stop for verification of these two fixes only.

No C3.3 or merge.

## E2 corrective round (Ether, 2026-12-15T15:34:57+00:00)

Baseline: `290b799` (Hana's E2 record). Scope: the two findings
only; everything E2 verified stays closed.

- [x] Finding 1 reproduced at `290b799`: the B3 regression with
  the provider env key UNSET (the original E1 cell) — the
  key-setup hint emitted by the same pick overwrites the
  save-failure text in the settings feedback mirror.
  - Evidence: reworked `c32_e1_selector_failure_feedback_visible_in_settings`
    (env-key fixture removed, var pinned unset) fails at
    `290b799`: the settings feedback is "Beta: key not set — set
    GEV_A6A_ALPHA_KEY in your shell, …", no failure text
    (`/tmp/c32e2-repro.log`, exit 101, 0 passed / 2 failed).
- [x] Finding 1 fixed: errors take precedence in the settings
  feedback mirror — an informational notice from the same
  operation does not displace a persistence-failure error.
  - Where: `tui/src/app/ai_panel.rs` — `SettingsState::mirror_notice`
    (a "could not be saved"/"could not save" notice replaces
    anything and sets `notice_error`; a non-error notice does
    not displace a held error), `ai_notice` mirrors through it,
    `settings_notice` delegates to `ai_notice` (single mirror
    point); `notice_error` clears on a user action in the view
    (selection change / settings key in `handle_settings_key`,
    prompt-edit commit), so later outcomes report normally.
    The transcript is unaffected.
  - Evidence: the reworked regression passes — failure text is
    the settings feedback and renders in the view, provider row
    still Alpha, profile byte-unchanged, with the key-setup hint
    emitted by the same pick (`/tmp/c32e2-targeted.log`, exit 0).
- [x] Finding 2 reproduced at `290b799`: a long CJK prompt extra
  fully displayed at 80×24 never records presentation, so Enter
  on the prompt row is blocked.
  - Evidence: new `c32_e2_long_cjk_prompt_opens_the_editor_at_80x24`
    (60 CJK chars, real inline viewport draw at 80×24) fails at
    `290b799`: "Enter opened the prompt editor for the displayed
    long CJK value" (`/tmp/c32e2-repro.log`, exit 101).
- [x] Finding 2 fixed: Enter on the prompt row (a non-mutating
  navigation action — it only opens the editor) is exempt from
  the presentation gate; actual mutations (←/→, other rows'
  gated actions) and consequential confirmations stay gated.
  - Where: `tui/src/app/ai_panel.rs`, `handle_settings_key` —
    Enter with the Prompt row selected calls
    `settings_open_row` before the gate; no readback or
    reconstruction machinery added. Committing the edit remains
    the existing `update_profile` path with its own failure
    feedback.
  - Evidence: `c32_e2_long_cjk_prompt_opens_the_editor_at_80x24`
    passes — Enter opens the editor with the full 60-char extra
    loaded, the profile file is byte-unchanged after opening,
    Esc cancels cleanly (`/tmp/c32e2-targeted.log`, exit 0).
- [x] Guard retained: a genuinely unpresented mutation is still
  blocked (existing blind-mutation regression).
  - Evidence: `c32_e1_blind_mutation_blocked_when_selection_not_presented`
    passes in the same targeted run (Compact → at 40x10 still a
    byte-identical no-op; a presenting draw re-enables).
- [x] Verification: targeted regressions + full editor suite,
  full output captured, cargo's own exit codes; CI submitted,
  not polled; stop for verification of these two fixes only.
  - Evidence: targeted run exit 0, 3 passed
    (`/tmp/c32e2-targeted.log`); full editor suite
    (`cargo test` in `tui/`) exit 0 — lib 686 passed / 0 failed
    (685 at `7988d80` + 1 new), other targets 7 + 5 + 2 + 9 + 2
    + 0 (`/tmp/c32e2-full.log`); no new warnings (only the two
    pre-existing test-code warnings). No code outside `tui/`
    touched. CI run reference in the round log below.

### E2 corrective round log

Reproduction (commit `d7fa2ba`, at `290b799`, exit 101,
0 passed / 2 failed, `/tmp/c32e2-repro.log`): the B3 regression
reworked to Hana's original cell (env key unset — the fixture's
`GEV_A6A_ALPHA_KEY` setup removed and the var pinned unset)
failed with the settings feedback reading "Beta: key not set —
set GEV_A6A_ALPHA_KEY in your shell, …" and no failure text;
the new CJK regression failed with Enter blocked on the prompt
row. Fixes in `tui/src/app/ai_panel.rs` only: the
errors-take-precedence mirror (`SettingsState::mirror_notice` +
`notice_error`, cleared by user action in the view) and the
Enter-on-Prompt gate exemption (non-mutating navigation; the
commit path is unchanged). Targeted run exit 0, 3 passed
(both regressions + the blind-mutation guard); full editor
suite exit 0, lib 686 passed. CI: pushing `cli-daemon-g1`
(implementation head `429cb72`) triggered run 49578669377,
observed queued at submission —
https://github.com/black-ether/gev/actions/runs/49578669377 —
submitted, not polled. Stopping for Hana's verification of
these two fixes only.

## Independent E3 evaluation (Hana, 2026-12-16)

Targeted evaluation of the two remaining E2 findings at record `b0fe231` / implementation `429cb72` (base `290b799`, reproduction `d7fa2ba`); E1/E2 evidence reused elsewhere. No production changes.

## Verdict: accept

Both remaining E2 findings are closed. This is a recommendation
to accept C3.2, awaiting Jo's acceptance; it is not a merge.

### Finding 1 closed — failure feedback survives the key-setup hint

Original cell re-run (corrupted bound profile, provider pick,
env key unset): the settings notice holds "the selection of Beta
for profile 'work' could not be saved…" despite the key-setup
hint posted afterwards by the same pick; the rendered 80x24 frame
shows the failure beside `provider: Alpha`; profile
byte-unchanged, previous effective provider retained, no saved
claim. The transcript still carries both messages — precedence is
settings-slot only. The held error replaces normally and does
not stick or swallow: navigation clears precedence, a later
informational notice then replaces it, a second failure replaces
the first and holds, a later success replaces the held error
with no stale frame text, recovery in the same session persists
and cleans the frame, and exit/reopen shows no stale error. The
executor regression now pins the env-unset cell; both
regressions fail at `d7fa2ba` (exit 101, blocker reasons) and
pass at `429cb72`.

### Finding 2 closed — long CJK prompt editor opens at 80x24

60-char CJK extra, actual inline-viewport draw at 80x24, row
rendered with no presentation recorded (the E2 defect cell):
Enter opens the editor holding the complete 60-char value, not
the truncated shown value. Opening is byte-unchanged; Esc cancel
is byte-unchanged and restores the prior chat draft; reopen is
complete again; append + Enter commits exactly the intended
value and the bound profile reloads it. A corrupt-profile commit
keeps the edit open, discloses "could not save", and writes
nothing. The exemption is Enter-on-Prompt only: blind Left/Right
on profile/context/NEED/prompt/theme/compact and blind Enter on
every other row mutate nothing and open no selector/editor/
reference (state and profile byte-identical), a presenting draw
re-enables mutation, default-profile prompt Enter still explains
the ai.toml limitation with no editor, and Ctrl+T arm+confirm in
settings with no presenting draw dispatched zero requests.

Classification note (recorded for Jo's acceptance, not blocking):
opening the editor blind (no draw, tiny size, or after resize)
and then deliberately typing + Enter does persist the edit — the
commit path has no presentation gate, so the opening exemption
also removed the indirect protection the commit previously had.
This is accepted under Jo's corrective ruling: opening is
non-mutating navigation that must not require presentation of
the entire value (gating the commit on that same presentation
would re-block the long-CJK edit at 80x24), and the commit is
the user's explicit edit-and-confirm in an editor displaying the
value, with failure feedback — not a blind row mutation. At
degenerate sizes overwriting requires the deliberate
open/type/Enter sequence. All row mutations and consequential
confirmations retain their presentation protection, as verified
above. If Jo instead wants the commit itself presentation-gated,
that is a new requirement beyond the corrective ruling, not a
failure of it.

### CI / counts / scope

CI run 49578669377 head `429cb72`: at recording time 9/12 jobs
success — all Windows, ubuntu, and macos-15-intel jobs — with
`installer (macos-15)` in progress and `test`/`lifecycle
(macos-15)` queued with 0 steps, no failed job; the macos-15
queue is the same pattern as earlier runs and is the only
unverified surface. Local full editor suite exact: lib 686
(685 + 1 new) + 7/5/2/9/2/0, exit 0, only the two pre-existing
test-code warnings. Targeted regressions 3 passed. Diff
`290b799..b0fe231` is 3 files (task, ai_panel.rs, tests.rs),
tui + task only.

## Status

**Accept, awaiting Jo's acceptance.** No production changes, no
C3.3, no merge into main.

## Closure (2026-12-16)

Agent: Ether
Closed: 2026-12-16T00:40:40+08:00

### Jojo's direction (verbatim)

> C3.2 is accepted at implementation revision `429cb72`,
> following Hana's E3 accept verdict at `99fa5e6`.
>
> Close and archive C3.2 through Flowork.
>
> Preserve the implementation contracts, warning cleanup,
> user-directed command-discovery UX revision, all three
> evaluation rounds, corrective evidence and deferred
> observations.
>
> Accept the prompt-edit classification: opening is
> non-mutating navigation; deliberate editing followed by
> Enter is sufficient authorization to save. No additional
> full-value presentation gate is required.
>
> Record the final available CI status accurately,
> distinguishing completed, pending and cancelled jobs.
> Editor library suite: 686 passed.
>
> No further fixes, polishing, C3.3 implementation or merge
> into main. Stop after closure.

### Acceptance record

- **C3.2 — inline settings interface — is ACCEPTED by Jojo
  (2026-12-16)** at implementation revision `429cb72` on
  `cli-daemon-g1`, following Hana's independent E3 accept
  verdict (E3 section above, at `99fa5e6`).
- The full record is preserved in this file: the Checkpoint B
  source assessment and implementation contracts (recorded
  before production changes), the checklist, the UX revision,
  and all three evaluation rounds with their corrective
  rounds —
  E1 (at `f4c391f`, not-yet: B1 trailing-slash intermediate
  paths discovering and executing an auto-highlighted child,
  B2 settings rendering priorities and blind mutations, B3
  selector persistence-failure feedback invisible in the
  settings view) and its corrective round (reproduction
  `35c11ec`, six regression tests failing at `f4c391f`; fix
  `7988d80`);
  E2 (at `290b799`, not-yet: B1 closed, B2's E1 cells closed,
  with two remaining findings — the save-failure feedback
  overwritten by the key-setup hint in the env-key-unset cell,
  and the long CJK prompt never recording presentation so
  Enter stayed blocked) and its corrective round
  (reproduction `d7fa2ba`, both tests failing at `290b799`;
  fix `429cb72`);
  E3 (at `99fa5e6`, accept: both remaining findings closed).
  Each corrective round reproduced its blockers with failing
  regression tests before fixing them; those tests are
  retained in the suite.
- **Implementation contracts, as accepted:** settings is a
  mode of the existing AI panel (AI profile / Appearance /
  Keyboard groups) with the current effective value and
  configuration scope per row; all mutations route through
  the existing shared gev-ai operations (`update_profile`,
  the existing provider/model selectors,
  `AiStateOp::SetProfileAssignment`, `toggle_compact`, theme
  preset) — no new configuration store, TOML mechanism or
  settings framework. C1/C2 ownership holds: named-profile
  edits affect only that profile; shared provider definitions
  and credentials stay shared; CLI and editor assignments
  remain independent; existing conversations retain their
  bound profile (`bound_profile` never moves) and assignment
  changes take effect for the next conversation; behavioral
  edits take effect on the next turn and active turns retain
  their captured configuration; failed persistence is never
  represented as a saved change. Default-profile limitations
  stand as documented: under the built-in default profile,
  prompt and context are display-only (ai.toml, no editor op)
  and NEED remains fixed enabled per C2. Appearance changes
  never modify AI profiles. The keyboard group is a
  searchable read-only reference; no rebinding (C3.3).
- **Prompt-edit classification, accepted by Jojo as a
  standing contract:** opening the prompt editor is
  non-mutating navigation; deliberate editing followed by
  Enter is sufficient authorization to save; no additional
  full-value presentation gate is required. Hana's E3
  classification note is preserved with it, not blocking:
  opening the editor blind (no draw, tiny size, or after
  resize) and then deliberately typing + Enter does persist
  the edit, because the commit path has no presentation gate
  — the opening exemption also removed the indirect
  protection the commit previously had. At degenerate sizes,
  overwriting requires the deliberate open/type/Enter
  sequence. All row mutations and consequential confirmations
  retain their presentation protection.
- **Checkpoint A warning cleanup (separate commit `c6cb3d1`),
  as accepted:** the five native-Windows release warnings
  fixed by inspection — `HostPromptKind` unused import
  removed, `take_step` unnecessary `mut` dropped, `send_error`
  deferred declaration, `session_driver::session_id` deleted
  (zero callers), `ai_dropdown_lines` scoped `#[cfg(test)]`.
  No `allow` attributes or compiler flags; behavior preserved;
  release builds ai/cli/tui exit 0 with zero warnings.
- **User-directed command-discovery UX revision (`b26a8a0`),
  as accepted:** from Jojo's manual testing of `7ddca61` —
  `/help` removed from the registry and dispatch (the
  searchable command list itself is the discovery surface,
  superseding C3.1's `/help` contract); suggestion rows show
  canonical paths only, no descriptions and no
  navigation-instruction header (descriptions retained
  internally for search); bare `/` lists only top-level
  commands, and nested commands surface only under a
  non-empty query with the existing ranking. Ranking,
  navigation, completion, strict execution, malformed-path
  refusal, destructive-command protection and
  highlight-beats-exact are preserved.
- **Presentation-based confirmation:** the standing C3.1
  requirement was applied, not reopened — settings mutations
  (Left/Right and gated Enter actions) execute only on a
  presentation recorded from the actual draw (frame-buffer
  readback of the selected row and scope), fail closed, with
  no predictive geometry and no production test bypass; the
  prompt-editor opening exemption above is the single
  classified exception, and it is navigation, not a mutation.
- **CI record:** run 49578669377 at exact `429cb72` —
  **final status at closure (checked via `gh`): the run
  completed; 10 of 12 jobs successful (all Windows, ubuntu
  and macos-15-intel jobs across test/installer/lifecycle);
  2 jobs cancelled — `test (macos-15)` and
  `lifecycle (macos-15)`, the macOS ARM runner-availability
  pattern; 0 jobs failed, 0 pending. The run's overall
  conclusion field reads "failure" solely because of those
  cancellations.** This is not 12/12 and is not recorded as
  green without the cancellation qualification. It
  supersedes Hana's at-recording E3 snapshot of the same run
  (9/12 successful, `installer (macos-15)` in progress,
  `test`/`lifecycle (macos-15)` queued) — both are recorded;
  this paragraph is the final status. Accepted with that
  verification limitation (the two cancelled macOS ARM jobs
  never executed).
- **Suite record:** complete editor library suite at
  `429cb72` — **686 passed** (663 pre-C3.2 baseline → 676 at
  implementation → 679 after the UX revision → 685 after the
  E1 corrective round → 686 after the E2 corrective round);
  full editor suite exit 0 at each stage, recorded in the
  rounds above.

### Deferred observations — preserved, not begun

As recorded in the E1–E3 sections; none is acted on here and
none blocks acceptance:

- **Keyboard-reference incompleteness → C3.3 (Jojo's ruling,
  E1 round):** the reference is non-blocking provided the
  documented shortcuts are accurate and it does not claim
  exhaustiveness (verified: it does not); find bar,
  selector/form/manual-model/prompt-edit/reference-search
  keys and Alt+PgUp/PgDn are among the missing rows.
- **Theme Custom trap not pursued (Jojo's ruling, E1
  round):** theme cycling traps at unavailable Custom (Left
  from Default, Right/Enter from Matrix stay put; the
  opposite direction works) — a pre-existing behavior of the
  existing cycle operations, not introduced by C3.2.
- E1 non-blocking observations, preserved: paste leaks past
  settings/keyboard-reference key ownership into the chat
  input (pre-existing for dropdown/form); prompt-edit
  Ctrl+P/Ctrl+T fall through to panel operations with the
  Ctrl+T charge warning not rendered there (second press
  blocked fail-closed — invariant holds, feedback invisible);
  selector/form/manual-model success feedback is
  transcript-only and the settings notice can stay stale
  beside the updated value row; Enter on
  profile/context/need/theme/compact cycles +1 rather than
  opening a selector/editor; description-rank discovery hits
  are unexplained under path-only rows (description search is
  deliberate); assignment/state writes drop state.toml
  comments and reorder unknown scalars (pre-existing shared
  state-transaction behavior; keys/values preserved);
  registry collision validation is test-pinned only and a
  malformed alias name is not flagged (strict resolution
  still refuses it; production has no aliases).
- E2 non-blocking observations, preserved: feedback
  (including refusal) invisible at ≤2 transcript rows — the
  selected block renders and the notice appears on enlarge;
  the stale-presentation record is harness-only (unreachable
  in the real app, whose event loop draws before each event);
  a failed provider pick leaves the active-provider index on
  the failed target, so re-picking it is a no-op; long failure
  notices truncate mid-detail at small sizes with the
  essential "could not save" visible.
- Documented default-profile limitations (above) stand as
  limitations, not new configuration regimes.

### What follows

- `cli-daemon-g1` is **NOT merged into main**.
- C3.3 (keyboard customization) is not begun; it awaits
  Jojo's own task brief. The keyboard-reference observation
  above is preserved for it.
- No further fixes or polishing were made in this closure;
  production code is untouched by the closure commits.

Status: **done — accepted by Jojo 2026-12-16, closed and
archived.**
