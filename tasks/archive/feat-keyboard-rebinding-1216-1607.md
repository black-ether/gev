# C3.3C — Keyboard rebinding and persistence

- Agent: Coder S
- Started: 2026-12-16T16:07:00+08:00
- Completed: 2026-12-16T16:41:33+08:00 (implementation + local
  verification; awaiting manual verification and independent
  evaluation; C3.3 milestone not marked accepted; not pushed or
  merged)
- Baseline: `cli-daemon-g1`, working tree clean at `d7810a9`
  (`l4.3c.1` repository metadata work, after the last known C3.3B
  implementation baseline `a3a2d9a`; intervening commit preserved).
  C3.3A/B task records read:
  `tasks/current/feat-keybinding-foundation-1216-1313.md`,
  `tasks/current/feat-shortcut-grid-1216-1400.md`.

## Preliminary verification

- Entry points under test: `ShortcutOverlay` opens from `?` (Shift+/) in
  plain view and over settings, and from `/settings/keyboard` /
  Enter on the settings Keyboard row.
- Keyboard matching in the current tree handles both terminal event
  shapes (`Char('?')` with or without SHIFT, and `Char('/')` with
  SHIFT, without Ctrl/Alt) in `shortcut_grid::is_open_key`; existing
  `c33b_question_mark_and_settings_command_open_the_overlay` covers both
  entry points and both key shapes.
- Executable-path evidence: the installed editor extension at
  `C:\Users\ncode\.config\gev\extensions\gev-editor\package\gev-editor.exe`
  is dated 2026-12-15 15:09 and contains no shortcut-grid marker
  (`grep -a "shortcuts ·"` = 0 matches); it predates the C3.3B grid
  commit `d9a357a` (2026-12-16 14:22). The current repository release
  binary `tui/target/release/gev-editor.exe` (built 2026-12-16 15:49)
  contains the marker (1 match). Conclusion: the reported Shift+?
  failure is an old-executable/extension-path issue, not a
  keyboard-event matching defect in the current source. No overlay
  redesign or entry-point code change required; manual verification
  must launch `tui/target/release/gev-editor.exe` (or rebuild/refresh
  the installed extension from it).

## Checklist

- [x] C1: effective bindings, overrides and context-aware conflict
      validation; physical-key checks reconciled with configurable
      actions.
- [x] C2: shortcut grid capture, conflict notices, alias cycling,
      mouse double-click, reserved explanations, input isolation.
- [x] C3: persistence in editor-owned state.toml, malformed override
      handling, failure notices, individual/all reset.
- [x] Focused regression tests covering the 16 required areas.
- [x] Full editor suite + native Windows release build, exits/warnings.
- [x] Report; local commits per checkpoint; no push/merge.

## Plan / log

- Baseline captured (logs in `tasks/current/feat-keyboard-rebinding-1216/`):
  `cargo test --all-targets` exit 0, `cargo build --release` exit 0.
- C1 (effective bindings and conflict validation): extended
  `tui/src/keybindings.rs` with `Keymap` (defaults + validated per-slot
  overrides), slot ids derived from canonical chord storage, folded
  alias association, exact-match captured chords, `parse_chord` /
  `storage_string`, `contexts_overlap`, modifier-semantics-aware
  `chords_overlap` (brute-forces concrete modifier bits under
  any/contains/without/exact), conflict validation against other
  effective bindings/reserved controls/higher-priority guards, and
  effective grid groups carrying tile binding metadata. Dispatch now
  reads `Model::keybindings` in view/edit/ask handlers; physical checks
  updated to follow resolved actions (comments force-offer disarm,
  outline-selection ask trigger) and key labels in comments/test-arm
  notices follow the effective binding. Tests: 6 new registry tests
  (12 total in keybindings) + `c33c_c1_...` dispatch test; full suite
  exit 0 — lib 724, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli
  2 passed, 0 failed/ignored (2 pre-existing warnings); log
  `c1-test.log`.
- C2 (shortcut grid interaction): `tui/src/app/shortcut_grid.rs`
  extended with overlay capture state (`Press key…` on the selected
  tile, notice row identifying the action/binding being replaced),
  Enter/double-click capture, Esc cancel, Tab/BackTab binding-alias
  cycling (capture and normal selection with compact notice), conflict
  rejection keeping capture active and displaying the conflicting
  action/context, unsupported-key and key-repeat handling, reserved
  tile explanations, mouse suppression during capture, effective-keymap
  refresh after assignment, and a compact footer. Model key routing in
  `tui/src/app.rs` now delegates to the grid handler; C3.1/C3.2/C3.3B
  isolation test updated for Enter starting capture. Focused tests
  `c33c_c2_...` cover capture/cancel/conflict/immediate display,
  double-click/alias/repeat/unsupported/resize, and draft/session
  isolation. Full suite exit 0 — lib 727, bin 7, ai_a7a 5, golden 2,
  highlight 9, state_cli 2 passed, 0 failed/ignored (2 pre-existing
  warnings); log `c2-test.log`.
- C3 (persistence and reset): extended the editor-owned viewer
  state (`tui/src/state.rs`: `ViewerState.keybindings` raw
  `[keybindings]` table, `StateOp::{SetKeybinding,RemoveKeybinding,ClearKeybindings}`,
  canonical render after scalar keys; `PersistedState.keybindings`) and
  `tui/src/app/prefs.rs` (`keymap_from_stored` validation/issue
  reporting, `persist_keybinding_op` direct locked transaction).
  `tui/src/app/shortcut_grid.rs` now persists assignments before
  updating the effective keymap, shows failure notices in the grid,
  and implements `r` individual restore / `R` (or Shift+r) full
  restore with footer documentation; stored invalid/conflicting
  entries stay raw on disk, are skipped visibly at startup and in the
  grid, and survive unrelated writes. Updated stale C3.3B/registry
  reserved metadata for the actual grid controls and the open-grid
  `?` control. Tests: state round-trip/raw-preservation test,
  `c33c_c3_...` persistence/restart/failure/malformed/restoration/
  associated-behavior/alias-slot tests. Full suite exit 0 — lib 733,
  bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed, 0
  failed/ignored, only the 2 pre-existing test warnings
  (`c3-test.log`); release build exit 0, no warnings
  (`release-build.log`).
- C3 persistence decision (recorded before implementation): extend the
  existing editor-owned `state.toml` viewer section
  (`tui/src/state.rs` `ViewerState`/`StateOp`) with an optional
  `[keybindings]` table keyed `"<action stable id>@<default slot id>" = "<captured chord>"`.
  Only overrides are stored (no duplicated default registry); the
  existing locked transactional writer preserves all unrelated
  fields/unknowns and invalid stored entries are kept raw and reported
  rather than rewritten on startup. Keybinding edits use a direct
  transaction so a failed write leaves both the effective binding and
  the persisted file unchanged.

## Report

- Outcome: done — checkpoints C1, C2 and C3 implemented, locally
  verified and committed on `cli-daemon-g1` (C1 `6fe87b4`, C2
  `b6dc4f3`, C3/closing commit from this record); awaiting manual
  verification and independent evaluation. C3.3 milestone not marked
  accepted. Not pushed or merged.
- Preliminary verification: the grid opens from `?` (Shift+/ both
  terminal event shapes) and `/settings/keyboard` / Keyboard row Enter
  in the current source and tests. The reported Shift+? failure is an
  executable-path issue: the installed extension editor at
  `C:\Users\ncode\.config\gev\extensions\gev-editor\package\gev-editor.exe`
  (2026-12-15 15:09) predates the C3.3B grid and contains no grid
  marker, while `tui/target/release/gev-editor.exe` (built 2026-12-16
  16:32) does. No overlay/entry-point code change was needed.
- What changed: `tui/src/keybindings.rs` (effective `Keymap` from
  defaults + per-slot overrides, slot ids from canonical chord storage,
  folded alias association, stored chord parse/format, modifier-aware
  overlap/conflict validation, effective grid groups with binding
  metadata, reserved grid/open-grid metadata);
  `tui/src/app.rs`, `tui/src/app/edit_session.rs`,
  `tui/src/app/ai_panel.rs` (dispatch reads `Model::keybindings`;
  comments force-offer, outline-selection ask trigger and
  connection-test disclosure follow effective bindings);
  `tui/src/app/shortcut_grid.rs` (capture `Press key…`, double-click,
  alias cycling, conflict/unsupported/reserved notices, immediate
  refresh, persistence gate, `r`/`R` restore, notice/footer rows);
  `tui/src/state.rs` and `tui/src/app/prefs.rs` (persistence and
  validation of stored overrides, issue reporting); `tui/src/app/tests.rs`
  and `tui/src/state.rs` tests. No dependencies, AI profile/shared
  config, daemon, CLI help, session metadata or gevh changes.
- Final configurable inventory: 38 configurable actions in 3 contexts
  (23 code view, 8 section editor, 7 ask panel), each with stable
  action ids and one or more binding slots; multiple aliases remain
  individual slots (e.g. `/` and Ctrl+F, Ctrl+Shift+Z and Ctrl+Y,
  q and Esc, Backspace and Delete), while folded terminal match
  aliases (uppercase Ctrl+C/A/X/F/P/T/Z/D etc.) belong to their slot
  and are replaced with it. Reserved inventory: 48 reserved control
  entries in `BINDINGS` covering code-view selection/clipboard copy and
  open-grid `?`; ask text send / slash command / command-mode
  navigation / prompt edit; find bar; provider selector (incl.
  provider/model ownership, Del and Ctrl+T confirmation); provider
  form; credential form; manual model entry; section-editor
  Ctrl+Backspace; settings navigation; and shortcut-grid manager
  controls (Esc close, arrow navigation, Enter rebind, Tab/BackTab
  alias switch, r/R reset).
- Conflict detection semantics: effective slots replace the identified
  action@slot's default chords with one exact-modifier chord; every
  other effective slot in the same or an overlapping context is
  checked for input-event overlap by testing all 16 concrete modifier
  bit combinations under the actual Any/Exact/Contains/Without rules
  (so plain `m` with Any overlaps Alt+m, Without(Ctrl) `c` overlaps
  Alt+c but not reserved Ctrl+C). Overlapping contexts are same
  context plus ask-panel ↔ command-mode and ask-panel ↔ prompt-edit;
  modal views that own all input (find bar, selector, forms, settings,
  grid) are mutually exclusive with the view beneath, allowing reuse.
  Validation also checks reserved `BINDINGS` entries and higher-priority
  fixed guards (open-grid `?`/Shift+/, fixed text/chat-input editing
  primitives). Rejection messages name the conflicting action label or
  reserved control and its context; reserved target tiles cannot
  capture. Capturing the slot's current key is a no-op.
- Persistence location/format: editor-owned `state.toml` (the existing
  viewer-owner persistence path, `gev_ai::paths` config dir), a
  `[keybindings]` table storing only overrides:
  `"<action stable id>@<slot id>" = "<chord>"`, where chord is the
  canonical storage form of the captured exact-modifier chord
  (`q`, `G`, `ctrl+shift+z`, `alt+pageup`, `space`). Writes use the
  existing locked transactional `StateOp` machinery; the raw table is
  parsed into `PersistedState.keybindings` and validated at the app
  boundary so unrelated fields and unknown/malformed entries are
  preserved. Invalid, unsupported or conflicting stored entries are
  skipped with issues shown in the startup status summary and inside
  the grid; startup never rewrites the file. Persistence failures leave
  the previous effective binding and the file unchanged with a red
  failure notice inside the grid. Reset controls: `Tab`/`Shift+Tab`
  cycles the selected binding slot (and during capture), `r` restores
  the selected binding, `R` or Shift+r restores all defaults; footer
  documents them. Both restore without touching unrelated preferences.
- Verification: baseline `cargo test --all-targets` in `tui/` exit 0 —
  lib 717, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed;
  baseline `cargo build --release` exit 0, no warnings
  (`baseline-*.log`). Final `cargo test --all-targets` exit 0 — lib
  733, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed; 0
  failed/ignored; only the same 2 pre-existing test warnings (`home`
  unused, unnecessary `mut`); log `c3-test.log`. Final Windows release
  build `cargo build --release` exit 0, no warnings
  (`release-build.log`); executable
  `tui/target/release/gev-editor.exe` (2026-12-16 16:32, 48,896,000
  bytes). Focused tests added: keybindings registry/effective/override/
  alias/case/modifier/context/reserved/merge/guard tests (12 total in
  module), state keybinding ops/raw-preservation test, `c33c_c1_...`,
  `c33c_c2_...` (capture/cancel/conflict/display, double-click/alias/
  repeat/unsupported/resize, draft/session isolation),
  `c33c_c3_...` (persistence/restart/restore/unrelated config, failed
  writes, malformed/conflicting stored overrides, associated behavior
  and confirmation safety, alias-slot restore). Existing C3.1/C3.2/
  session title/C3.3B tests retained and passing.
- Manual verification: in `tui/` run `cargo test --all-targets` and
  `cargo build --release`; launch
  `tui/target/release/gev-editor.exe` (not the stale installed
  extension copy) on a file, open `?`, navigate, Enter on a configurable
  tile, press a key (try `z` on theme), confirm `Press key…`, conflict
  rejection with action/context and retry, Esc cancel, double-click,
  Tab alias cycling, reserved tile explanation, `r` and `R` reset,
  Esc/`?` recovery; verify `state.toml` `[keybindings]` entries and
  restart persistence; test malformed/conflicting stored entries by
  hand-editing state.toml; check comments force-offer after rebinding
  m and ask-panel Ctrl+T disclosure after rebinding Ctrl+T.
- Left over / limitations: the installed extension copy under
  `.config/gev/extensions/gev-editor` remains the older executable
  (not overwritten here); function/unsupported terminals keys are
  rejected during capture; Tab is reserved for grid alias cycling and
  Esc cancels capture so neither can be captured (stored overrides may
  still name them where valid); rebinding a slot replaces folded match
  aliases with one exact-modifier chord; a malformed non-table
  `keybindings` value is preserved until the user explicitly edits or
  resets bindings, at which point the container is replaced; `MAP.md`
  was not edited per AGENTS permission rule (its `keybindings.rs`
  navigation description may still mention shortcut reference rows).
  No push, CI or merge performed.

## Prompt (verbatim)

# C3.3C — Keyboard rebinding and persistence

Repository: `C:\Users\ncode\scripts\gev`

Branch: `cli-daemon-g1`

Last known implementation baseline: `a3a2d9a`

Environment: native Windows, PowerShell, Rust MSVC.

Read the current AGENTS.md and C3.3A/B task records. Verify the current HEAD and working-tree status. Preserve any intervening committed work.

## Objective

Complete the keyboard shortcut interface by implementing actual keybinding customization, context-aware conflict detection and persistent user overrides.

Reuse the existing keybinding registry and full-viewport shortcut grid.

Implement the following checkpoints in one run, committing each completed checkpoint separately.

## Preliminary verification

Verify that the existing shortcut grid opens through both `?` (Shift+/) and `/settings/keyboard`.

The user previously reported that Shift+? did not open the grid, possibly because an older executable was launched. Establish whether this is an executable-path issue or an actual keyboard-event matching defect.

Correct a reproduced entry-point defect if necessary. Do not redesign the overlay.

## Checkpoint C1 — Effective bindings and conflict detection

Extend the existing keybinding registry to resolve effective bindings from built-in defaults and user overrides.

The registry must remain the authoritative source for both actual keyboard dispatch and shortcut grid presentation.

Requirements:

- Preserve exact default behavior when no overrides exist.
- Use stable action identifiers, not display labels or grid positions.
- Preserve multiple existing bindings for the same action.
- Make individual bindings replaceable without unintentionally removing unrelated aliases.
- Preserve case-sensitive distinctions and supported modifier combinations.
- Clearly distinguish configurable bindings from reserved controls.

Conflict detection must respect actual application contexts and dispatch precedence.

The same shortcut may be used by actions in mutually exclusive contexts. Reject assignments that collide with another effective binding, reserved control or higher-priority handler in an overlapping context.

Account for the existing exact/contains/without/any modifier matching semantics. Comparing serialized chord strings alone is insufficient.

Inspect physical-key checks that remain outside the registry, especially:

- Outline selection and AI ask behavior.
- Comments force-offer handling.
- Selection and clipboard precedence.
- AI confirmation arming and disarming.
- Ctrl+T connection-test confirmation.
- Provider and model selector ownership.

Where a configurable action has associated behavior outside the registry, ensure rebinding preserves the complete action semantics. Otherwise, explicitly classify that binding as reserved and explain why.

Do not introduce a generic input framework.

## Checkpoint C2 — Shortcut grid interaction

Preserve the existing grouped grid layout, colors, compact spacing and selected-border highlight.

Interaction:

- Arrow keys navigate spatially.
- Mouse click selects a tile.
- Enter begins rebinding the selected configurable shortcut.
- Double-click begins rebinding the clicked configurable shortcut.
- Capture the next actual keyboard event, including its modifiers.
- Esc cancels capture without changing anything.
- A valid, conflict-free binding is assigned immediately.
- A conflicting binding is rejected, with the conflicting action and context displayed in the overlay.
- Keep the original binding unchanged on rejection.
- Allow another key to be attempted without reopening the editor.

During capture, replace the selected tile's shortcut text with a compact `Press key…` indicator.

Do not introduce a separate text-entry field or confirmation dialog for ordinary rebinding.

If an action has multiple aliases, provide a compact way to identify which binding is being replaced. Do not silently discard the remaining aliases.

Reserved tiles remain visible but cannot be rebound. Enter on a reserved tile displays a concise explanation.

Keep the shortcut manager's entry and escape controls recoverable. Do not allow users to configure themselves out of the interface.

Preserve underlying editor state, AI drafts, selections and conversations. Captured keyboard events and mouse interactions must not leak into the underlying application.

Handle terminal key repeat, unsupported key events, resize and small viewport conditions using existing event and rendering mechanisms.

## Checkpoint C3 — Persistence and reset

Store user overrides in editor-owned configuration using existing persistence infrastructure where suitable.

Inspect the current editor state/configuration format before choosing the representation. Record the decision and rationale.

Requirements:

- Store overrides rather than duplicating the entire default registry.
- Do not use AI profiles or shared provider configuration.
- Preserve unrelated configuration fields.
- Apply valid overrides on subsequent editor launches.
- Successful changes take effect immediately without restart.
- Persistence failures leave both the previous effective binding and persisted configuration unchanged.
- Display a clear failure notice inside the shortcut grid.
- Handle malformed, conflicting or unsupported stored overrides safely and visibly.
- Do not silently rewrite or destroy invalid configuration during startup.

Provide restoration of an individual binding and restoration of all default bindings.

Use compact controls consistent with the existing grid. Document their shortcuts in the footer.

Restoration must not modify unrelated editor preferences.

Do not introduce dependencies or a separate persistence framework.

## Verification

Establish the current test baseline before production changes.

Add focused regression tests covering:

1. Default behavior with no overrides.
2. Actual dispatch through a rebound shortcut.
3. Removal of the replaced binding without removing unrelated aliases.
4. Case and modifier distinctions.
5. Allowed reuse across exclusive contexts.
6. Rejection of overlapping-context conflicts.
7. Conflicts involving reserved controls and modifier matching.
8. Preservation of associated action behavior and confirmation safety after rebinding.
9. Keyboard capture, cancellation and mouse double-click.
10. Input isolation while the overlay is open.
11. Immediate agreement between displayed and effective bindings.
12. Persistence across restart.
13. Failed writes and malformed stored overrides.
14. Individual and complete restoration of defaults.
15. Preservation of unrelated configuration.
16. Existing session ID/title presentation and C3.1/C3.2 behavior.

Test actual input-handler and persistence paths rather than relying entirely on isolated registry tests.

Do not add presentation-based authorization requirements to ordinary navigation, key capture or reversible rebinding. Preserve existing consequential-action confirmation mechanisms.

Run the complete editor suite and native Windows release build. Capture full output, actual exit codes and compiler warnings.

## Completion

Maintain the Flowork task record.

Commit after each completed checkpoint:

- C1: Effective bindings and conflict validation.
- C2: Grid capture and assignment interaction.
- C3: Persistence and reset.

Report:

- Final configurable and reserved binding inventory.
- Conflict detection semantics.
- Persistence location and exact storage format.
- Reset controls.
- Remaining terminal-specific limitations.
- Test results and release-build executable path.
- Local manual verification instructions.

Stop for user verification and independent evaluation. Do not mark the complete C3.3 milestone accepted.

Do not push or merge.

## Scope exclusions

- No shortcut grid redesign.
- No new dependencies.
- No shared AI configuration changes.
- No daemon changes.
- No session metadata changes.
- No geh integration.
- No CLI help or plugin rename.
- No C4 implementation.
- No unrelated maintenance.

Keep the implementation proportionate. Extend the foundation already established in C3.3A/B rather than replacing it.
