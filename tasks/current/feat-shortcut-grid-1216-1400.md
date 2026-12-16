# C3.3B — Keyboard shortcut grid

- Agent: Coder S
- Started: 2026-12-16T14:00:00+08:00
- Completed: (pending)
- Baseline: `cli-daemon-g1`, working tree clean at `1a76c77`.
  C3.3A keybinding foundation accepted/archived? (record under
  `tasks/current/feat-keybinding-foundation-1216-1313.md`).

## Report

(pending)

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

- [ ] Task record committed before production changes.
- [ ] Shortcut grid overlay module with registry-derived groups/tiles.
- [ ] `?` and `/settings/keyboard` entry points; Esc restores prior view.
- [ ] Text-input ownership of `?`.
- [ ] Spatial keyboard navigation, mouse click, wheel scrolling,
      visibility, resize, input isolation.
- [ ] Obsolete read-only shortcut-reference presentation removed.
- [ ] Focused tests for all verification items.
- [ ] Full editor suite + release build with exit codes/warnings.
- [ ] Report; local commits; clean tree; no push/merge.

## Plan / log
