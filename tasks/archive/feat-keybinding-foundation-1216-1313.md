# C3.3A — Keybinding foundation

- Agent: Coder S
- Started: 2026-12-16T13:14:01+08:00
- Completed: 2026-12-16T13:32:43+08:00 (implementation + local
  verification; awaiting manual verification; not pushed or merged)
- Baseline: `cli-daemon-g1`, working tree clean at `3c6e213`
  (`bdb1348` + the user's `workflow update` commit touching only
  `AGENTS.md`). C1, C2, C3.1 and C3.2 accepted and archived.

## Report

- Outcome: done — checkpoint A implemented, locally verified and
  committed on `cli-daemon-g1`; awaiting manual verification. Not
  pushed and not merged.
- What changed: added `tui/src/keybindings.rs` (editor-owned,
  UI-independent keybinding registry: typed key/modifier/chord
  representation, stable `ActionId` identifiers, labels, shortcut
  groups, interaction contexts, default bindings, configurable-vs-
  reserved distinction, specificity-based resolver, registry-derived
  shortcut reference rows, validation); migrated ordinary configurable
  shortcuts in view, section editor and ask panel to registry-backed
  dispatch while reusing existing action handlers and preserving the
  existing routing hierarchy; made the settings read-only shortcut
  reference consume registry metadata (including reserved fixed
  controls); added registry validity/case/modifier/context tests and a
  dispatch regression test; documented the new module in `MAP.md`.
- Migrated actions: 38 configurable actions, all in `BINDINGS` with
  stable ids — code view (23): quit (`q`/`Esc`), move up/down
  (`Up`/`Down`), page up/down, scroll page up/down (`Alt+PageUp/Down`),
  first/last (`g`/`G`), collapse/expand (`Left`/`Right`), enter edit
  (`Enter`), compact (`c`), comments (`m`), theme (`t`), ask (`a`),
  open find (`/` or `Ctrl+F`), next/previous match (`n`/`N`), select
  all rows (`Ctrl+A`), extend selection (`Shift+Up/Down`), delete
  selected rows (`Backspace`/`Delete` into draft); section editor (8):
  save (`Ctrl+S`), undo (`Ctrl+Z`), redo (`Ctrl+Shift+Z`/`Ctrl+Y`),
  copy (`Ctrl+C`), cut (`Ctrl+X`), select all (`Ctrl+A`), find
  (`Ctrl+F`), leave editor (`Esc`); ask panel (7): close/cancel stream
  (`Esc`), toggle provider selector (`Ctrl+P`), test connection
  (`Ctrl+T`), scroll transcript up/down (`Up`/`Down`), page transcript
  up/down (`PgUp`/`PgDn`).
- Fixed controls deliberately left outside configurable dispatch:
  outline-selection and rendered-text selection/clipboard precedence
  layer in `handle_key` (`Ctrl+C` copy of rendered selection, `Esc`
  clear, arbitrary-key clear, outline-selection `a` ask trigger, view
  `Ctrl+C` no-op guard, conditional outline-selection `Delete`/
  `Backspace` handling); edit pending Reload/Discard confirmations and
  all text-entry primitives (`Enter` split, `Backspace`/`Delete`,
  arrows/Home/End with Ctrl/Shift, `Ctrl+Backspace`, printable chars);
  search bar `/` ownership and query editing; AI command suggestions
  (Up/Down/Tab/Esc and command-shaped Enter); C3.2 settings and
  keyboard-reference view ownership incl. presentation gate and
  prompt-edit Enter/Esc; provider/model dropdown, provider form,
  credential form and manual model entry (navigation, text editing,
  consent `y`, Delete/Ctrl+D/Ctrl+T confirmation operations); comments
  `m` force-offer disarm; AI connection-test and provider-removal arm/
  disarming and presentation authorization. These are recorded as
  reserved metadata in `BINDINGS` where the reference shows them.
- Files changed: `tui/src/keybindings.rs` (new), `tui/src/lib.rs`
  (module export), `tui/src/app.rs` (`handle_key`), 
  `tui/src/app/edit_session.rs` (`handle_edit_key`),
  `tui/src/app/ai_panel.rs` (`handle_ai_key`, settings shortcut rows),
  `tui/src/app/tests.rs` (registry dispatch regression; C3.2 reference
  test now reads registry rows), `MAP.md` (navigation line), this task
  record + evidence logs. Architectural boundary: registry logic lives
  only in `tui/src/keybindings.rs`, depends only on the existing
  `crossterm` input types, never reaches into Ratatui, AI transport or
  profile persistence; dispatch consumes `resolve`/`resolve_key_event`
  from its existing handlers.
- Verification: baseline `cargo test --all-targets` in `tui/` exit 0 —
  lib 686, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed,
  0 failed/ignored (`baseline-test.log`); baseline `cargo build
  --release` exit 0, no warnings (`baseline-release.log`). Final full
  editor suite: `cargo test --all-targets` in `tui/` exit 0 — lib 693,
  bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed, 0 failed/
  ignored (`final-test.log`); targeted `cargo test --lib keybindings::`
  exit 0 (6 passed), `cargo test --lib c33a_` exit 0 (1 passed).
  Release build: `cargo build --release` in `tui/` exit 0, no warnings
  (`release-build.log`). Existing two test-only warnings (`home`
  unused, unnecessary `mut`) are unchanged from baseline; no new
  warnings.
- How: read all keyboard handlers and the C3.2 reference; recorded the
  inventory/precedence/modifier contracts in this task file and
  committed the assessment (`3338b59`) before production edits. Built
  one `BINDINGS` table (configurable actions + reserved fixed controls),
  a specificity resolver (exact > contains > without > any, preserving
  uppercase/lowercase and modifier distinctions), registry-derived
  reference rows, and migrated only the ordinary commands to
  `resolve`/`resolve_key_event` dispatch. Implemented in
  `3d29fdc`; the registry-dispatch regression, reflection tests and
  MAP.md line follow in the closing commit.
- Manual verification: in `tui/` run `cargo test --all-targets` and
  `cargo build --release`; run `gev-editor <file>` and check view keys
  (`q`/`Esc`, `g`/`G`, `n`/`N` after `/`, `c`, `m`, `t`, `a`, `Ctrl+F`,
  `Alt+PageUp/Down`, `Shift+Up/Down`, `Ctrl+A`, `Delete` on selection,
  `Ctrl+C` no-op), edit keys (`Enter`, `Ctrl+S`, `Ctrl+Z`,
  `Ctrl+Shift+Z`/`Ctrl+Y`, `Ctrl+C/X/A/F`, dirty `Esc` + `y`/`n`/`Esc`),
  ask-panel keys (`a`, `Esc`, `Ctrl+P`, `Ctrl+T` twice, `/settings/
  keyboard` search and scroll), and confirmation flows and reference rows show
  the expanded fixed controls.
- Left over / limitations: no shortcut grid, mouse navigation, key
  capture, rebinding, conflict detection or binding persistence (B/C);
  settings reference is generated from registry metadata, while the
  compact `--help` page remains prose; fixed controls listed above are
  intentionally not configurable in A. Remote push/CI deferred per
  instruction. Unrelated concurrent edits appeared in the working tree
  during this task in `ai/src/ailog.rs`, `ai/src/session.rs` and
  `tui/src/app/ai_panel.rs` (conversation-title work, not made by this
  task); they are left untouched and are not part of these commits.
- Evidence: logs in
  `tasks/current/feat-keybinding-foundation-1216-1313/`
  (`baseline-*`, `kb-test.log`, `c33a-test.log`, `final-test.log`,
  `release-build.log`).

## Prompt (verbatim)

# C3.3A — Keybinding foundation

## Baseline

Repository: `C:\Users\ncode\scripts\gev`

Branch: `cli-daemon-g1`

Expected baseline: `bdb1348`

Environment: native Windows, PowerShell, Rust MSVC.

C1, C2, C3.1 and C3.2 are accepted and archived.

Verify the working tree and baseline before modifying production code. Do not discard unrelated local changes.

## Objective

Establish a small, shared keybinding registry for gev-editor that can subsequently support a keyboard shortcut grid and configurable bindings.

This checkpoint is an internal architecture change. Existing keyboard behavior must remain unchanged.

C3.3 is divided into:

- A: Keybinding foundation — this task.
- B: Full-viewport shortcut grid with keyboard and mouse navigation.
- C: Rebinding, conflict detection and persistence.

Implement A only.

## 1. Source assessment

Inspect the existing keyboard event handlers, including:

- Top-level application dispatch in `tui/src/app.rs`.
- Document viewer and navigation.
- Editing mode.
- Search bar.
- AI chat input.
- Command discovery.
- Settings mode.
- Provider/model selectors and forms.
- Text selection and clipboard operations.
- Confirmation arming and disarming.
- Existing read-only keyboard shortcut reference.

Produce an inventory of actual bindings, their actions, contexts, aliases, modifier handling and precedence.

Distinguish configurable application shortcuts from fundamental text-entry behavior and fixed modal controls.

Record the inventory and implementation contracts in a Flowork task file before changing production code.

## 2. Keybinding registry

Introduce a small editor-owned module, for example `tui/src/keybindings.rs`.

Represent bindings using typed structures for:

- Stable action identifiers.
- Human-readable action labels.
- Shortcut groups.
- Keyboard event representation.
- Applicable interaction contexts.
- Default bindings.
- Whether a binding is configurable or reserved.

The exact structure should follow the source assessment.

Keep registry logic independent of Ratatui rendering, AI transport and profile persistence.

Do not introduce a new crate or dependency.

Design the registry so the future shortcut grid and keyboard dispatch can consume the same definitions.

## 3. Dispatch migration

Move ordinary configurable application shortcuts to registry-backed resolution.

Reuse the existing action handlers. Do not rewrite the actions themselves.

Preserve the existing event-routing hierarchy. Do not replace all keyboard handlers with a single global match or introduce a generic event framework.

In particular, preserve:

- Ordinary text input and cursor movement.
- Uppercase/lowercase distinctions, such as `g` versus `G` and `n` versus `N`.
- Existing modifier combinations.
- Context-specific reuse of keys.
- Text-selection and clipboard precedence.
- AI panel and search-bar input ownership.
- Existing confirmation arming, presentation authorization and disarming behavior.
- C3.1 command interaction and C3.2 settings interaction.

Fixed modal controls and text-editing primitives may remain in their existing handlers. Document these explicitly rather than forcing every key event into the configurable registry.

The registry must be the actual source of truth for migrated bindings, not a second descriptive table that can drift from dispatch.

## 4. Shortcut reference

Where practical, make the existing read-only shortcut reference consume registry metadata.

Include fixed controls accurately where necessary.

Do not build the new shortcut grid yet. That is checkpoint B.

## 5. Future compatibility

Prepare stable identifiers and context definitions suitable for future binding overrides.

Context-aware conflict detection will be implemented in checkpoint C.

Do not add configurable binding persistence, custom TOML parsing, key capture or a new configuration file in this checkpoint.

Do not alter gev-ai profiles or shared provider configuration.

## 6. Verification

Establish the pre-change test baseline.

Retain regression tests covering:

- Registry uniqueness and valid default definitions.
- Actual registry-backed dispatch.
- Existing action behavior.
- Modifier and case distinctions.
- Context-specific key reuse.
- Text-entry behavior.
- Modal input precedence.
- Selection and clipboard behavior.
- Existing AI commands and settings.
- Existing consequential confirmation mechanisms.

Prioritize behavioral equivalence through actual input-handler paths rather than duplicating large numbers of isolated registry tests.

Run the complete editor suite on native Windows, capturing full output and Cargo's actual exit codes.

Build the editor in release mode and verify no new compiler warnings.

## 7. Completion

Commit the source assessment before production changes.

Commit after each substantial completed implementation unit.

Update MAP.md where appropriate.

Report:

- Binding inventory and migrated actions.
- Fixed controls deliberately left outside configurable dispatch.
- Files changed and architectural boundaries.
- Test counts and actual exit codes.
- Native Windows release-build result.
- Manual verification instructions.
- Remaining limitations.

Stop after checkpoint A with local commits and a clean working tree. Leave pushing and remote CI until after local manual verification.

## Scope exclusions

- No shortcut grid or overlay.
- No mouse-navigation implementation.
- No key capture or rebinding.
- No user binding persistence.
- No keyboard shortcut changes.
- No unrelated UI maintenance.
- No CLI help or plugin rename.
- No gevh integration.
- No C4 implementation.
- No merge into main.

Keep the implementation proportionate. The goal is a reliable foundation for configurable shortcuts, not a comprehensive rewrite of the editor's input system.

## 1. Source assessment

### Baseline evidence

- `git status --porcelain` clean before this record; HEAD `3c6e213`
  (`workflow update`, AGENTS.md only) on `cli-daemon-g1`, one commit
  after `bdb1348`.
- Pre-change `cargo test --all-targets` in `tui/`: exit 0; lib 686,
  bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed; 0
  failed/ignored; log
  `tasks/current/feat-keybinding-foundation-1216-1313/baseline-test.log`.
- Pre-change `cargo build --release` in `tui/`: exit 0, no warnings;
  log
  `tasks/current/feat-keybinding-foundation-1216-1313/baseline-release.log`.

### Routing hierarchy (actual precedence)

1. `Model::handle_key` (`tui/src/app.rs`):
   - comments-force offer disarmed by any key whose code is not
     `Char('m')` (modifiers ignored);
   - in plain view (`edit.is_none() && !ai.open && !search.bar_open`):
     outline-selection shortcuts (`Ctrl+A`/`Char('a'|'A')` with CONTROL,
     `Shift+Up/Down`, `Backspace/Delete` when `view_selection` is set);
   - rendered-text selection precedence (`edit.is_none()` and either
     selection exists): `Esc` clears unless it is the outline-selection
     AI-ask trigger (`a` with panel closed), `Ctrl+C/C` copies selection,
     any other key clears the selection before continuing;
   - search bar owns all keys while open (`handle_bar_key`);
   - `edit.is_none() && modifiers == ALT` exactly: `Alt+PageUp/Down`
     scroll by viewport height (runs before the AI-panel branch);
   - AI panel owns all keys while open (`handle_ai_key`);
   - edit mode owns all keys while active (`handle_edit_key`);
   - plain view dispatch (`Esc`/`q`, `Ctrl+C` no-op guard, `c`, `m`,
     `t`, `a`, `Ctrl+F`/`/`, `n`/`N` without CONTROL, arrows,
     `PgUp/PgDn`, `g`/`G`, `Enter`, `Left`/`Right`).
2. `handle_ai_key` (`app/ai_panel.rs`): modal owners in order
   dropdown → credential form → model entry → provider form → settings
   (prompt-edit `Enter`/`Esc` handled there; otherwise text input),
   then Ctrl+T arm/disarm, command suggestions, command-shaped `Enter`,
   Ctrl+T test connection, second arm/disarm, then panel shortcuts/text.
3. `handle_edit_key` (`app/edit_session.rs`): pending Reload and
   pending Discard confirmations swallow keys first; then edit
   shortcuts, Enter/Backspace/Delete/arrows/Home/End/text insertion.
4. `handle_bar_key` (`app/find_bar.rs`) owns query text/navigation.
5. Settings (`handle_settings_key`) and shortcut-reference view own
   all keys while open; presentation authorization gates settings
   mutations.

### Actual binding inventory

Modifier shorthand: `any` = handler matches `key.code` and ignores
modifiers; `ctrl+` = `modifiers.contains(CONTROL)`; `exact alt` =
`modifiers == ALT`; `!ctrl` = CONTROL absent.

#### Configurable application shortcuts migrated in A

| Context | Key(s) | Action / handler | Modifier semantics |
|---|---|---|---|
| code view | `q`, `Esc` | quit viewer (`return true`) | any |
| code view | `Up`, `Down` | move selection ±1 | any |
| code view | `PageUp`, `PageDown` | page selection ±1 | any |
| code view | `Alt+PageUp/Down` | scroll viewport ±page (`scroll_by`) | exact ALT |
| code view | `g`, `G` | first / last row | any; case distinct |
| code view | `Left`, `Right` | collapse selected / expand deeper | any |
| code view | `Enter` | enter edit on selected row | any |
| code view | `c` | toggle compact | any without CONTROL (Ctrl+C guard wins) |
| code view | `m` | toggle comments | any |
| code view | `t` | cycle theme preset | any |
| code view | `a` | open ask panel | any (Ctrl+A outline selection wins) |
| code view | `/`, `Ctrl+F` | open find bar | `/` any; Ctrl+F only lowercase `f` with CONTROL |
| code view | `n`, `N` | next / previous match | without CONTROL; case distinct |
| code view | `Ctrl+A` (`a`/`A`+CONTROL) | select all outline rows | ctrl; uppercase alias accepted |
| code view | `Shift+Up/Down` | extend outline selection | contains SHIFT |
| code view | `Backspace`, `Delete` | delete selected outline rows into draft | any, only when `view_selection` set |
| section editor | `Ctrl+S` | save (`save_edit`) | lowercase `s` + CONTROL |
| section editor | `Ctrl+Z` | undo | lowercase `z` + CONTROL |
| section editor | `Ctrl+Shift+Z`, `Ctrl+Y` | redo | `z`+CONTROL+SHIFT, folded `Z`+CONTROL, lowercase `y`+CONTROL |
| section editor | `Ctrl+C` (`c`/`C`) | copy selection | ctrl; uppercase alias |
| section editor | `Ctrl+X` (`x`/`X`) | cut selection | ctrl; uppercase alias |
| section editor | `Ctrl+A` (`a`/`A`) | select all text | ctrl; uppercase alias |
| section editor | `Ctrl+F` (`f`/`F`) | open find bar | ctrl; uppercase alias |
| section editor | `Esc` | leave editor (discard confirmation if dirty) | any |
| ask panel | `Esc` | cancel stream or close panel | any |
| ask panel | `Ctrl+P` (`p`/`P`) | toggle provider selector | ctrl; uppercase alias |
| ask panel | `Ctrl+T` (`t`/`T`) | test active provider connection (two-press arm + disclosure) | ctrl; uppercase alias |
| ask panel | `Up`, `Down` | scroll transcript ±1 | any |
| ask panel | `PageUp`, `PageDown` | scroll transcript ±visible rows | any |

Fixed text-entry behavior evaluated after these in the same handler:
AI input `Enter` send/apply/toggle, `Backspace/Delete`, `Left/Right`,
`Home/End`, printable chars (`!ctrl && !alt`); edit mode
`Enter` split, `Backspace` (Ctrl word-delete), `Delete`, arrows
(Ctrl word-move, Shift extend), `Home/End`, printable chars
(`!ctrl && !alt`); search bar text editing.

#### Fixed modal controls and reserved behavior left in handlers

- Selection/clipboard precedence layer in `handle_key`: outline
  selection `Ctrl+A`, `Shift+Up/Down`, `Backspace/Delete`; rendered-text
  selection `Esc` clear, `Ctrl+C/C` copy, arbitrary-key clear; the
  outline-selection `a` ask trigger; view-mode `Ctrl+C` no-op guard.
- Edit confirmations: pending Reload (`y` reload; other keys dismiss;
  Ctrl+C/X inert and non-dismissing), pending Discard (`y` discard,
  `n`/`Esc` keep editing; others inert); Ctrl+Backspace word delete;
  text movement/selection keys.
- AI modal controls: provider/model dropdown (Esc, Ctrl+P,
  Tab/Right/BackTab/Left, Up/Down, Enter, Backspace/char filter,
  Delete provider arm/confirm, Ctrl+T test arm/confirm); provider form
  (Esc, Tab/BackTab/Up/Down, Enter, Left/Right, Backspace/Delete,
  chars, both Auth cycling/field editing, `y` plaintext-storage
  consent); credential form (Esc, Enter, Ctrl+D, text editing, `y`
  consent); manual model entry (Esc, Enter, text editing); settings
  view (`Esc`, Up/Down, Left/Right, Enter with presentation gate,
  prompt-edit Enter/Esc; settings keyboard-reference view `Esc`,
  Up/Down, Backspace, filter chars); command suggestions (Up/Down,
  Tab, Esc, command-shaped/unknown Enter handling); C3.1 command
  interaction and C3.2 settings interaction untouched.
- Search bar (`handle_bar_key`): Esc close, Enter/Shift+Enter and
  Up/Down cycle, Backspace/Delete/Left/Right/Home/End/printable edit.
- Confirmation arming/disarming: comments `m` force offer, AI test
  arm (`Ctrl+T` exempts itself and Up/Down/PgUp/PgDn; presentation
  authorization gates second press; every other key disarms), provider
  remove arm (Delete; navigation keys keep the arm), form key-delete
  arm, consent prompts (`y` approves, any other key stands down).
- Text-entry primitives in all input surfaces (character insertion,
  cursor movement, selection extension, word movement, Home/End,
  Backspace/Delete, Enter newline/send/confirm).

### Existing shortcut reference

- `app/ai_panel.rs` `SHORTCUTS` (32 rows) is a static descriptive
  table read by `settings_shortcut_hits` and the settings Keyboard
  view; it mirrored handlers by hand (C3.2 deferred observation:
  missing find bar, selector/form/model-entry/prompt-edit/reference
  search keys and Alt+PageUp/Down; some contexts simplified).
- `help.rs` is the compact CLI `--help` page (45-line cap); it stays a
  concise prose summary in A.

## 2. Implementation contracts

1. Add `tui/src/keybindings.rs` (re-exported from `lib.rs`),
   editor-owned and UI-independent: typed `Key`, `Modifiers`,
   `KeyChord` (match policy: Any/Exact/Contains/Without),
   `InputKey` (own representation + crossterm conversion), `Context`,
   `ShortcutGroup`, stable `ActionId` (with stable string ids),
   `BindingSpec` (action, label, group, context, defaults,
   configurable/reserved) and one `BINDINGS` table. No Ratatui, AI
   transport, profile persistence or new dependency.
2. `resolve(context, input) -> Option<ActionId>` scans ONLY
   configurable bindings in that context and picks the most specific
   matching chord (exact > contains/bit-count > without > any; table
   order breaks ties). Matching preserves every existing modifier and
   case distinction, including uppercase aliases where handlers
   currently accept them.
3. `handle_key` (plain view + outline-selection actions),
   `handle_edit_key` (main edit actions after pending confirmations)
   and `handle_ai_key` (after modal/command routing, arm exemption
   derived from resolved action) call `resolve` and dispatch to the
   existing action handlers. No migrated key is matched by code in the
   handlers; reserved controls remain explicitly documented in place.
4. The settings read-only reference is rendered from registry metadata
   (`shortcut_rows` / binding specs) including reserved fixed controls;
   no hand-maintained duplicate shortcut table remains for it.
5. No rebinding, key capture, persistence, TOML parsing or config file;
   stable ids/contexts prepare C; conflict detection remains deferred
   to C; `gev-ai` profiles and provider config untouched.

## Checklist

- [x] Source assessment recorded before production changes and
      committed.
  - Evidence: assessment commit `3338b59` (record + baseline logs).
- [x] Registry module with typed structures, uniqueness/validity tests.
  - Where: `tui/src/keybindings.rs`, `tui/src/lib.rs`.
  - Evidence: `cargo test --lib keybindings::` exit 0 — 6 passed
    (log `kb-test.log`).
- [x] Dispatch migration for view, edit and ask-panel actions with
      routing hierarchy, selection/clipboard precedence, confirmations,
      commands and settings preserved.
  - Where: `tui/src/app.rs` (`handle_key`), `tui/src/app/edit_session.rs`
    (`handle_edit_key`), `tui/src/app/ai_panel.rs` (`handle_ai_key`).
- [x] Read-only shortcut reference consumes registry metadata including
      fixed controls.
  - Where: `tui/src/keybindings.rs` (`shortcut_rows`),
    `tui/src/app/ai_panel.rs` (`settings_shortcut_hits`).
- [x] Regression tests for registry validity, registry-backed dispatch,
      case/modifier distinctions, context reuse, text entry, modal
      precedence, selection/clipboard, AI commands/settings and
      consequential confirmations.
  - Where: `tui/src/keybindings.rs` tests (registry validity,
    defaults, case/modifier distinctions, redo shapes, context reuse,
    reserved controls, reference rows) and
    `tui/src/app/tests.rs::c33a_registry_resolves_and_dispatches_view_edit_and_ask_actions`;
    existing editor suite retained for text-entry, modal precedence,
    selection/clipboard, AI command/settings and confirmation flows.
  - Evidence: `cargo test --lib keybindings::` exit 0 (6 passed);
    `cargo test --lib c33a_` exit 0 (1 passed); full suite below.
- [x] Full editor suite on native Windows captured with Cargo exit
      codes; release build with no new warnings.
  - Evidence: `cargo test --all-targets` exit 0 — lib 693, bin 7,
    ai_a7a 5, golden 2, highlight 9, state_cli 2 passed; 0 failed/
    ignored (`final-test.log`); `cargo build --release` exit 0, no
    warnings (`release-build.log`); baseline logs preserved.
- [x] MAP.md navigation updated where appropriate; final report; local
      commits; no push/merge.
  - Where: `MAP.md` gev-editor tree adds `tui/src/keybindings.rs`.
  - Evidence: assessment commit `3338b59`; implementation commit
    `3d29fdc`; follow-up commit for this report/tests/MAP/evidence.
  - Note: working tree contains unrelated concurrent edits in
    `ai/src/ailog.rs`, `ai/src/session.rs`, `tui/src/app/ai_panel.rs`
    observed during the task; left untouched and not committed here.
    All files changed by this task are committed; no push performed.

## Plan / log

- Assessment commit `3338b59` (source assessment + baseline logs).
- Registry module `tui/src/keybindings.rs` (`BINDINGS`, typed
  keys/chords/contexts/groups/stables ids, resolver, reference rows,
  validation) with 6 unit tests; `cargo test --lib keybindings::` exit 0.
- Dispatch migration in `app.rs`, `app/edit_session.rs`,
  `app/ai_panel.rs`; reference now reads registry rows; full editor
  suite (`cargo test --all-targets`) exit 0 — lib 692, bin 7,
  ai_a7a 5, golden 2, highlight 9, state_cli 2 passed (`test-after-dispatch.log`).
- Registry-dispatch regression test added (`c33a_...`) with targeted
  run exit 0; MAP.md navigation line added; release build exit 0 no
  warnings (`release-build.log`); final full editor suite exit 0 —
  lib 693, bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2 passed
  (`final-test.log`). Report finalized; local commits only; no push.
- Parked awaiting manual verification (task record kept under
  `tasks/current/`; not archived until acceptance).
