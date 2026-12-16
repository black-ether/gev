# C3.3 — Final UI refinement and appearance controls

- Agent: Coder S
- Started: 2026-12-16T17:13:27+08:00
- Completed: 2026-12-16T17:37:00+08:00 (implementation + local verification;
  awaiting local visual verification; not pushed or merged)
- Baseline: `cli-daemon-g1` @ `b9edac8`, working tree clean.
- Baseline verification: `cargo test --all-targets` in `tui/` exit 0 —
  lib 733, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed;
  0 failed/ignored; 2 pre-existing test warnings (`baseline-test.log`).
  `cargo build --release` exit 0, no warnings
  (`baseline-release.log`). Logs under
  `tasks/current/feat-final-ui-1216-1713/`.

## Prompt (verbatim)

# C3.3 — Final UI refinement and appearance controls

Repository: gev

Branch: `cli-daemon-g1`

Implement against the current HEAD. Follow AGENTS.md and preserve all completed C3.3 functionality.

## 1. Simplify the keyboard shortcut grid

The current grid exposes too much of the internal keybinding registry. It should be a shortcut customization interface, not an exhaustive keyboard event reference.

- Show configurable application shortcuts only.
- Hide reserved/fixed controls from the grid while retaining them internally for conflict detection, dispatch precedence and validation.
- Remove empty groups, including Modal and Text entry where applicable.
- Replace sentence-length descriptions with concise action names, preferably one to three words, such as Save, Undo, Theme, Expand, Find, Next match and Open AI.
- Remove repeated context descriptions and fixed prefixes from tiles. Group headings provide context.
- Each tile contains only the action name in white and its keybinding in dark gray.
- Keep keybindings readable against the background.
- Preserve thin borders and the white selected border.
- No filled selection background.
- Reduce horizontal and vertical spacing between tiles to one terminal cell.
- Use smaller tiles and responsive column counts suited to the shorter labels.
- Keep essential grid controls in the compact footer rather than displaying them as individual tiles.

Preserve all existing rebinding, alias selection, conflict detection, mouse interaction, persistence and restoration functionality.

## 2. Keyword filtering in the shortcut grid

Make the shortcut grid searchable.

- Press `/` to activate a compact keyword filter.
- Filter immediately as the user types.
- Match action names, shortcut text and group names, case-insensitively.
- Hide non-matching tiles and empty groups.
- Reflow the remaining tiles into the existing grid layout.
- Enter exits filter editing and allows navigation and rebinding within the filtered results.
- Esc clears the filter before closing the grid.
- Keep the selected tile valid and visible when results change.
- Display a compact no-results message when nothing matches.
- Prevent filter input from triggering underlying application shortcuts or key capture.
- Document the filter control in the footer.

Do not introduce fuzzy-search dependencies or a separate search dialog.

## 3. Chrome bar and Git repository bar visibility

Add two independent appearance settings:

- `/settings/ui/chrome`
- `/settings/ui/git`

Expose them under the Appearance group in the existing `/settings` interface, alongside Theme and Compact mode.

Requirements:

- Toggle each bar independently using the existing settings interaction.
- Apply visibility changes immediately.
- Persist both preferences across editor restarts.
- Preserve existing visibility behavior when no preference is configured.
- Reuse existing visibility state and rendering mechanisms wherever available.
- Correctly reclaim the space occupied by hidden bars.
- Keep mouse hit testing and viewport calculations consistent with the rendered layout.
- Store preferences in editor-owned configuration, not AI profiles.
- Expose both toggles as configurable actions in the shortcut grid, initially unassigned unless an existing default binding is already established.

Do not redesign either bar or change its content.

## 4. Remove redundant AI input metadata

Remove the provider/model text currently displayed above the AI panel's text input field.

For example:

`→ DeepSeek-V4.1-Flash-1214 @ www.moyu.cn`

Remove this entire redundant display line, regardless of the configured provider or model.

Preserve provider/model information in the existing AI panel chrome and selectors.

Preserve the native session ID, conversation title, streaming status and credential status.

Reclaim the freed row where appropriate. Do not remove functional notices, warnings or confirmation disclosures.

## 5. Verification

Add focused regression tests covering:

- Reserved controls hidden from the grid but still enforced during conflict detection.
- Concise registry-derived shortcut presentation.
- Keyword filtering, selection, navigation and rebinding within filtered results.
- Filter input ownership and Esc behavior.
- Independent chrome/Git bar visibility.
- Visibility persistence across restart.
- Viewport geometry and mouse interaction with either or both bars hidden.
- Assignment and dispatch of the new visibility-toggle shortcuts.
- Removal of redundant AI input metadata without affecting functional feedback.
- Existing C3.3 rebinding and persistence behavior.

Run the complete editor suite and native Windows release build.

Commit each substantial change separately.

Report the exact executable path, test counts, exit codes, persistence representation and remaining limitations.

Stop for local visual verification.

## Scope

No new dependencies, unrelated refactoring, daemon changes, session metadata changes, gevh changes or C4 implementation.

Do not push or merge.

## Checklist

- [x] Shortcut grid simplification (configurable only, concise names,
      hidden reserved, spacing/layout/footer, styles).
- [x] Keyword filter (`/`, immediate matching, reflow, Enter/Esc,
      selection validity, no-results, input ownership, footer).
- [x] Chrome bar and Git repository bar visibility settings,
      commands, persistence, immediate application, layout/mouse
      consistency, unassigned shortcut actions.
- [x] Remove redundant AI input provider/model metadata while
      preserving functional feedback and chrome.
- [x] Focused regression tests for all required areas.
- [x] Complete editor suite and native Windows release build.
- [x] Report; separate local commits; no push/merge.

## Plan / log

- Baseline captured (logs under this task's directory): full suite
  exit 0, lib 733 + 7 + 5 + 2 + 9 + 2 passed; release exit 0, no
  warnings.
- `30dbb4d`: task record and baseline evidence.
- `282af7d` (shortcut grid simplification + keyword filter):
  `tui/src/keybindings.rs` — configurable-only `grid_groups`, concise
  one-to-three-word action labels, empty reserved-only groups omitted
  (reserved entries retained for conflict/dispatch/validation);
  `tui/src/app/shortcut_grid.rs` — tiles show only white action name
  and dark-gray keybinding, one-cell horizontal/vertical gaps, smaller
  minimum tile width (18), compact footer, `/` keyword filter
  (case-insensitive match on action names, keys, group names),
  immediate reflow, Enter exits filter editing, Esc clears filter
  before closing, selection clamp/refit, compact no-results message,
  filter input ownership; `tui/src/app/tests.rs` — updated C3.3B/C
  expectations and added `c33d_shortcut_*` filter/presentation tests;
  `tui/src/keybindings.rs` tests updated with reserved-hidden test.
- `4a25e2f` (chrome bar / Git repository bar visibility): added
  `chrome_bar` to viewer state/ops/prefs (`state.toml`, default shown),
  `SettingId::ChromeBar` + `RepoBar` under Appearance (`chrome bar`,
  `git repository bar`), commands `/settings/ui/chrome` and
  `/settings/ui/git`, immediate toggles with persisted preferences;
  panel chrome row accounted in `panel_rows`/`panel_content_rows` and
  moved out of the draw when hidden so its row is reclaimed; mouse
  chip hit spans cleared/gated when hidden and `desired_height`/
  `content_height` stay consistent; new configurable actions
  `view.toggle_chrome_bar` and `view.toggle_git_bar` start unassigned
  (`defaults: &[]`, slot id `unassigned`) and dispatch in the view;
  registry `SlotBinding` primary/default become optional; tests
  `c33d_chrome_and_git_bars_*`, `c33d_hidden_bars_*`,
  `c33d_visibility_shortcuts_*` added.
- `1bcd1d8` (AI input metadata): `ai_preview` drops every
  `→ <model> @ <host>` segment and streaming becomes `asking…`; panel
  chrome session/provider/model/title/status and credential/key/model
  warnings, token/selection previews, soft-cap notice and draft-ready
  notice remain; preview row omitted when empty (row reclaimed for the
  transcript). Tests `c33d_ai_input_preview_*` and two existing
  preview assertions updated.
- Final verification: `cargo test --all-targets` in `tui/` exit 0 —
  lib 741, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed;
  0 failed/ignored; only the 2 pre-existing test warnings
  (`final-test.log`). `cargo build --release` in `tui/` exit 0, no
  warnings (`release-build.log`); executable
  `C:\Users\ncode\scripts\gev\target\release\gev-editor.exe`
  (2026-12-16 17:35, 48,948,224 bytes).

## Report

- Outcome: done — implementation and local verification complete;
  awaiting local visual verification. Four local commits on
  `cli-daemon-g1`; not pushed or merged.
- What changed:
  - `tui/src/keybindings.rs`: concise configurable action labels
    (Quit, Up, Theme, Find, Open AI, Save, Undo, etc.), grid contains
    configurable actions only with reserved controls hidden (still in
    `BINDINGS` for conflict validation/dispatch precedence), empty
    groups omitted, optional/unassigned binding slots; new actions
    `ViewToggleChromeBar` (`view.toggle_chrome_bar`) and
    `ViewToggleGitBar` (`view.toggle_git_bar`), initially unassigned.
  - `tui/src/app/shortcut_grid.rs`: tile rendering (white action name,
    dark-gray keybinding, no context/fixed prefix, dark-gray borders,
    white selected border, no fill), one-cell gaps, 18-column minimum
    responsive tiles, compact footer documenting `/ filter`, and the
    modal keyword filter (immediate case-insensitive matching over
    action names/keys/group names, empty-group hiding, reflow,
    selection validity/visibility, no-results message, Enter exits
    editing, Esc clears before closing, input ownership).
  - `tui/src/state.rs`, `tui/src/app/prefs.rs`, `tui/src/app.rs`,
    `tui/src/app/ai_panel.rs`, `tui/src/app/mouse.rs`,
    `tui/src/commands.rs`: `chrome_bar` viewer preference and
    `/settings/ui/chrome`; `/settings/ui/git` maps to the existing
    `repo_bar` preference; both exposed under Appearance, toggle
    independently with immediate effect, persist in `state.toml`, and
    reclaim their rows; chrome hide removes the AI panel top border
    title, clears chip hit spans, gates mouse chip hit testing, and
    keeps `desired_height`/`content_height`/draw geometry consistent.
  - `tui/src/app/ai_panel.rs`: removed provider/model `→ model @ host`
    text from every `ai_preview` branch (streaming preview is
    `asking…`) and skip the preview row when empty; preserved chrome
    provider/model/session id/title/streaming/key status, preview
    token/selection segments, soft-cap/draft-ready notices and
    credential warnings.
- How: single registry-derived tile list (one tile per configurable
  action); filter keeps unfiltered `base_groups` and rebuilds filtered
  `groups` with selection clamp and forced refit; chrome bar height
  split into `panel_content_rows()` + chrome row so default geometry is
  unchanged and hiding reclaims one row; unassigned actions create one
  `unassigned` slot that accepts `action@unassigned` overrides and
  reverts to unassigned on restore.
- Persistence representation: editor-owned `state.toml` (viewer slice):
  `chrome_bar = true|false` and `repo_bar = true|false` (absent means
  shown when applicable; both default shown). Shortcut overrides remain
  in the `[keybindings]` table as
  `"<action stable id>@<slot id>" = "<chord>"`; the new toggles store
  `"view.toggle_chrome_bar@unassigned" = "<chord>"` and
  `"view.toggle_git_bar@unassigned" = "<chord>"` only when assigned.
- Verification: baseline `cargo test --all-targets` in `tui/` exit 0
  (lib 733, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2; 0
  failed/ignored; 2 pre-existing test warnings); final
  `cargo test --all-targets` exit 0 — lib 741, bin 7, ai_a7a 5, golden
  2, highlight 9, state_cli 2 passed; 0 failed/ignored; same 2
  pre-existing warnings (`final-test.log`). Final Windows release build
  `cargo build --release` in `tui/` exit 0, no warnings
  (`release-build.log`); executable
  `C:\Users\ncode\scripts\gev\target\release\gev-editor.exe`
  (48,948,224 bytes, 2026-12-16 17:35). Focused tests added:
  `c33d_shortcut_grid_shows_configurable_concise_tiles_and_spacing`,
  `c33d_shortcut_filter_matches_names_keys_groups_and_reflows`,
  `c33d_shortcut_filter_selection_validity_no_results_and_input_ownership`,
  `c33d_chrome_and_git_bars_toggle_persist_independently_and_reclaim_space`,
  `c33d_hidden_bars_keep_mouse_hit_testing_and_geometry_consistent`,
  `c33d_visibility_shortcuts_start_unassigned_assign_persist_and_dispatch`,
  `c33d_ai_input_preview_removes_provider_model_metadata_and_preserves_feedback`,
  plus `keybindings::tests::reserved_controls_are_hidden_from_grid_but_still_enforced`
  and updated concise/registry/grid tests; all existing C3.3
  rebinding/persistence tests pass.
- Left over / limitations: reserved/fixed controls are intentionally
  absent from the grid (their metadata remains internal for conflict
  validation and dispatch guards, so grid-only reserved explanations are
  no longer reachable); the keyword filter is plain case-insensitive
  substring matching (no fuzzy search, no separate dialog), and filter
  editing consumes all keys except Enter/Esc/Backspace/printable input;
  hiding the chrome bar hides the AI panel title row only when the
  user's stored preference is off (default behavior unchanged); the
  legacy installed extension copy under
  `.config/gev/extensions/gev-editor` is untouched; `MAP.md` was not
  edited per AGENTS (its `keybindings.rs` line may still say shortcut
  reference rows). Task awaits local visual verification; not pushed
  or merged.
