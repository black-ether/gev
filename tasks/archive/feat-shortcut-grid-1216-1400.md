# C3.3B — Keyboard shortcut grid

- Agent: Coder S
- Started: 2026-12-16T14:00:00+08:00
- Completed: 2026-12-16T14:22:36+08:00 (implementation + local
  verification; awaiting local visual verification; not pushed or
  merged)
- Baseline: `cli-daemon-g1`, working tree clean at `1a76c77`. C3.3A
  keybinding foundation record:
  `tasks/current/feat-keybinding-foundation-1216-1313.md`.

## Report

- Outcome: done — checkpoint B implemented, locally verified and
  committed on `cli-daemon-g1`; awaiting local visual verification.
  Not pushed and not merged.
- What changed: replaced the settings read-only shortcut reference
  with a dedicated full-viewport shortcut grid overlay
  (`tui/src/app/shortcut_grid.rs`) backed by the C3.3A keybinding
  registry. `tui/src/keybindings.rs` now derives grid groups/tiles
  from `BINDINGS` metadata (`grid_groups`, `ShortcutTile`,
  `ShortcutGridGroup`, `ShortcutGroup::ALL`) — labels, semantic
  groups, contexts, shown default chords, and configurable-vs-
  reserved status; paired actions joined by `reference_group` share
  one tile. The old `shortcut_rows`/`ShortcutRow` reference API and
  the settings `keyboard_view`/`kb_filter`/`kb_scroll`/
  `settings_shortcut_hits` presentation are removed. The overlay
  renders compact bordered tiles in a responsive grid by semantic
  group with plain headings, white action labels, gray key/context
  text, dark-gray inactive borders, white selected border only (no
  selection background), `fixed ·` prefix for reserved controls, and
  a compact footer. `?` (or Shift+/) opens it from the plain view
  (before selection clearing) and from the settings row view;
  `/settings/keyboard` and Enter on the settings Keyboard row open
  the same overlay over the settings view; Esc closes it, restoring
  the untouched view underneath. While open it owns all keyboard and
  mouse input (arrows navigate spatially, click selects by the last
  draw's actual tile hit rects, wheel scrolls, selected tile kept
  visible, resize reflows columns and keeps selection visible);
  underlying document, selection, drafts, AI conversation, settings
  and input state are preserved. `desired_height` claims the full
  allowed viewport while the overlay is open.
- Files changed: `tui/src/app/shortcut_grid.rs` (new module),
  `tui/src/app.rs` (module/field/modal input routing, desired
  height), `tui/src/app/render.rs` (overlay draw over the existing
  inner viewport), `tui/src/app/ai_panel.rs` (settings/command entry
  points; obsolete keyboard reference view removed),
  `tui/src/keybindings.rs` (registry-derived grid metadata; old
  reference rows removed), `tui/src/commands.rs` (description/doc),
  `tui/src/app/tests.rs` (C3.2 keyboard tests updated; 10 focused
  C3.3B tests added). No dependencies, shared config, daemon or CLI
  changes. `MAP.md` was not modified (AGENTS permission rule);
  reported inaccuracy: its `keybindings.rs` line still says
  "shortcut reference rows".
- How: built the grid layout from one pure `compute_layout` shared by
  drawing, navigation, visibility and hit-testing; drawing paints
  cells directly through the existing ratatui buffer (no new
  rendering framework) and records clipped drawn tile rects as the
  mouse hit-test ground truth; spatial navigation picks nearest tile
  in the chosen direction (nearest row then nearest horizontal
  center for Up/Down), so incomplete rows and group boundaries are
  predictable; resize detects a viewport-size change, recomputes the
  layout, refits the selected tile and clamps scroll.
- Verification: baseline `cargo test --all-targets` in `tui/` exit 0
  — lib 695, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2
  passed; 0 failed/ignored; 2 pre-existing test warnings
  (`baseline-test.log`); baseline `cargo build --release` exit 0, no
  warnings (`baseline-release.log`). Focused `cargo test --lib c33b`
  exit 0 — 10 passed; `cargo test --lib keybindings::` exit 0 — 6
  passed; `cargo test --lib c32_keyboard` exit 0 — 1 passed;
  `cargo test --lib c32_nested` exit 0 — 1 passed. Final full editor
  suite `cargo test --all-targets` in `tui/` exit 0 — lib 705, bin 7,
  ai_a7a 5, golden 2, highlight 9, state_cli 2 passed; 0 failed/
  ignored; only the same 2 pre-existing test warnings
  (`final-test.log`). Native Windows release build
  `cargo build --release` in `tui/` exit 0, no warnings
  (`release-build.log`).
- Manual verification: in `tui/` run `cargo test --all-targets` and
  `cargo build --release`; run `gev-editor <file>`, press `?` (or
  Shift+/) and check the full-viewport grid: groups/headings,
  compact tiles (white labels, gray keys/context, dark-gray borders),
  selected tile white border only, no filled selection, `fixed ·`
  reserved tiles, arrows across rows/incomplete rows/groups, click
  selection, wheel scrolling, selected tile staying visible, and
  resizing (narrow widths) reflowing predictably; Esc returns to the
  document unchanged. In the ask panel check `?` inserts into chat
  input, `/settings/keyboard` opens the grid over settings, Esc
  returns to settings then chat, and session id/title chrome remains
  intact; check the settings Keyboard row Enter opens the same grid
  and `?` in edit/search inputs still inserts the character.
- Left over / limitations: no rebinding, key capture, conflict
  detection, persistence or reset (C3.3C); Enter does nothing in the
  grid. `MAP.md` mentions the old "shortcut reference rows" wording
  for `keybindings.rs` (not edited per AGENTS). Task record kept under
  `tasks/current/` pending local visual verification, matching the
  C3.3A checkpoint convention.

## Prompt (verbatim)

# C3.3B — Keyboard shortcut grid

Repository: gev

Branch: `cli-daemon-g1`

Expected baseline: `1a76c77`

Read the current AGENTS.md and C3.3A task record. Verify HEAD and working-tree status before implementation.

Preserve the completed keybinding foundation and session identity/title implementation.

## Objective

Replace the existing read-only keyboard shortcut reference with a dedicated, full-viewport shortcut grid backed by the C3.3A keybinding registry.

This checkpoint implements presentation and navigation only. Rebinding and persistence belong to C3.3C.

## Access

- Press `?` (Shift+/ on a US keyboard) to open the overlay.
- `/settings/keyboard` opens the same overlay.
- Esc closes it and restores the previous application view.
- Opening the overlay must not discard drafts, selections, conversation state or existing settings state.
- Respect text-input ownership. Typing `?` into an editable text field must continue to insert the character rather than open the overlay.

## Visual design

- Occupy the full existing application viewport.
- Organize shortcuts into groups using registry metadata.
- Render compact tiles in a grid, not a vertical list.
- Action names in white.
- Keybinding text in gray.
- Thin, dark-gray borders around inactive tiles.
- Highlight only the selected tile's border in white.
- No filled selection background.
- Minimal spacing between tiles.
- Group headings without surrounding panels.
- Responsive column count according to available width.
- No lengthy per-shortcut descriptions.
- Compact navigation footer.

Keep the appearance consistent with the existing terminal application. Do not introduce a new rendering framework.

## Navigation

- Left/Right/Up/Down navigate spatially between tiles.
- Mouse click selects a tile.
- Mouse wheel scrolls overflowing content.
- Keep the selected tile visible during keyboard navigation.
- Handle incomplete grid rows, group boundaries and terminal resizing predictably.
- Mouse hit testing must use the actual rendered tile geometry.
- The overlay owns relevant keyboard and mouse events while open. Events must not leak into the underlying document or AI panel.

Enter-based key capture and double-click rebinding are deferred to C3.3C. Do not simulate successful rebinding.

## Registry integration

Use the existing keybinding registry as the source of truth for shortcut labels, groups, contexts and current default bindings.

Include reserved controls where appropriate and distinguish them from configurable shortcuts.

Do not create another independently maintained shortcut inventory.

Remove the obsolete shortcut-reference presentation once the replacement is functional.

## Verification

Add focused tests for:

- Both entry points.
- Closing and restoring the previous view.
- Text-input ownership of the question-mark character.
- Spatial navigation across rows and groups.
- Mouse selection and scrolling.
- Resize behavior and narrow terminal dimensions.
- Input isolation while the overlay is open.
- Registry-derived shortcut content.
- Preservation of session identity/title presentation and existing keyboard dispatch.

Run the editor suite and native Windows release build. Record actual exit codes and compiler warnings.

Commit substantial completed units separately.

Stop after C3.3B for local visual verification.

## Scope exclusions

No rebinding, key capture, conflict detection, configurable persistence or reset functionality.

No new dependencies, shared configuration changes, daemon changes, gevh changes, CLI redesign or unrelated maintenance.

Do not push or merge.

## Baseline evidence

- HEAD `1a76c77` on `cli-daemon-g1`; `git status --porcelain` empty.
- `cargo test --all-targets` in `tui/`: exit 0; lib 695, bin 7,
  ai_a7a 5, golden 2, highlight 9, state_cli 2 passed; 0 failed/
  ignored; 2 pre-existing test warnings (`unused variable: home`,
  `variable does not need to be mutable`); log
  `tasks/current/c33b-baseline-test.log`.
- `cargo build --release` in `tui/`: exit 0, no warnings; log
  `tasks/current/c33b-baseline-release.log`.

## Checklist

- [x] Task record committed before production changes.
  - Evidence: `7938d0f`.
- [x] Shortcut grid overlay module with registry-derived groups/tiles.
  - Where: `tui/src/app/shortcut_grid.rs`,
    `tui/src/keybindings.rs` (`grid_groups`, `ShortcutTile`,
    `ShortcutGridGroup`, `ShortcutGroup::ALL`).
- [x] `?` and `/settings/keyboard` entry points; Esc restores prior view.
  - Where: `tui/src/app.rs` (`handle_key`, `open_shortcut_grid`),
    `tui/src/app/ai_panel.rs` (`CommandId::SettingsKeyboard`,
    `settings_open_row`, `handle_settings_key`).
- [x] Text-input ownership of `?` (plain view only; edit/AI/search/
  settings prompt-edit keep inserting `?`).
- [x] Spatial keyboard navigation, mouse click, wheel scrolling,
      visibility, resize, input isolation.
  - Where: `ShortcutOverlay::move_selection`, `handle_key`,
    `handle_mouse`, `ensure_visible`, `draw_overlay`,
    `handle_key`/`handle_mouse` modal guards.
- [x] Obsolete read-only shortcut-reference presentation removed.
  - Where: removed `shortcut_rows`/`ShortcutRow`,
    `SettingsState::{keyboard_view,kb_filter,kb_scroll}`,
    `settings_shortcut_hits`, and the reference render branch.
- [x] Focused tests for all verification items.
  - Where: `tui/src/app/tests.rs` 10 `c33b_*` tests;
    `tui/src/keybindings.rs` `grid_groups_derive_tiles_from_registry_metadata`;
    `c32_keyboard_reference_is_searchable_and_accurate` and
    `c32_nested_commands_focus_their_setting` updated to the overlay.
  - Evidence: `cargo test --lib c33b` exit 0 — 10 passed.
- [x] Full editor suite + release build with exit codes/warnings.
  - Evidence: `final-test.log` exit 0, 705+7+5+2+9+2 passed, 0
    failed, only baseline's 2 test warnings; `release-build.log`
    exit 0, no warnings.
- [x] Report; local commits; clean tree; no push/merge.
  - Evidence: baseline/assessment commit `7938d0f`, implementation
    commit `d9a357a`, closing commit for this report/logs; no push.

## Plan / log

- Baseline at `1a76c77`, clean tree; baseline suite/release captured.
- `7938d0f`: task record + baseline evidence.
- `d9a357a`: registry grid metadata, shortcut overlay module,
  registry/render/input integration, obsolete reference removal,
  focused tests; focused `c33b` 10 passed, `keybindings::` 6 passed,
  C3.2 keyboard/nested tests passed.
- Full suite `cargo test --all-targets` in `tui/` exit 0 — lib 705,
  bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed,
  0 failed/ignored, 2 pre-existing warnings (`final-test.log`);
  `cargo build --release` exit 0 no warnings (`release-build.log`).
- Parked awaiting local visual verification (task record kept under
  `tasks/current/`; not archived until acceptance).
