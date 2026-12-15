# C3.2 — Inline settings interface

- Agent: Ether
- Started: 2026-12-15T09:00:42+00:00
- Completed: 2026-12-15T09:27:29+00:00 (implementation + local verification; CI submitted, awaiting Hana's E1)
- UX revision: 2026-12-15 (follow-up below) — `/help` removed, suggestion rows path-only with no header, bare `/` lists top-level commands only; revised implementation handed to Hana for C3.2 E1.
- Baseline: `cli-daemon-g1` at `62bab71` (C3.1 closure). C1, C2, C3.1 accepted and archived.

## Outcome

- Outcome: done — C3.2 implemented, verified locally, CI submitted; awaiting Hana's E1 evaluation. Not merged to main. A focused UX-revision follow-up (Jojo's manual testing of `7ddca61`) then removed `/help`, made suggestion rows canonical-path-only with no navigation header, and made bare `/` list only top-level commands (nested commands surface under non-empty queries); settings interface and configuration behavior unchanged — the revised implementation is what goes to Hana's C3.2 E1.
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
