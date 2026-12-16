# C3.3 — Final UI refinement and appearance controls

- Agent: Coder S
- Started: 2026-12-16T17:13:27+08:00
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

- [ ] Shortcut grid simplification (configurable only, concise names,
      hidden reserved, spacing/layout/footer, styles).
- [ ] Keyword filter (`/`, immediate matching, reflow, Enter/Esc,
      selection validity, no-results, input ownership, footer).
- [ ] Chrome bar and Git repository bar visibility settings,
      commands, persistence, immediate application, layout/mouse
      consistency, unassigned shortcut actions.
- [ ] Remove redundant AI input provider/model metadata while
      preserving functional feedback and chrome.
- [ ] Focused regression tests for all required areas.
- [ ] Complete editor suite and native Windows release build.
- [ ] Report; separate local commits; no push/merge.

## Plan / log

- Baseline captured (logs under this task's directory): full suite
  exit 0, lib 733 + 7 + 5 + 2 + 9 + 2 passed; release exit 0, no
  warnings.
