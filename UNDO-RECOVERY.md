# UNDO-RECOVERY — a real undo for gev-editor (pre-A8i checkpoint)

Status: **COMPLETE + STAGED** on `windows-w5-verify` and
`wip/undo-checkpoint`, awaiting Jojo's review + Windows
verification. A8i NOT begun. Baseline: `4f549b8` (A8h
follow-up 4 staged).

Decision (Jojo, 2026-12-08): gev-editor gets a REAL undo
before A8i, bound to Ctrl+Z. The A8i plan's §1.1 had
established there was no undo stack — only the EditState
buffer discipline (edits touch nothing until Ctrl+S; Esc
discards; the save is hash-guarded) — so post-save edits
were irreversible in-editor. Jojo's concern was exactly
that post-save irreversibility, so this checkpoint's undo
**crosses the save boundary**: an undo that died at
Ctrl+S would not have met the requirement.

## Key availability — verified before building

- **Ctrl+Z is free.** No production code matched it:
  `KeyCode::Char('z')` appeared only in tests, as plain
  typing. The terminal runs in crossterm raw mode
  (`terminal::enable_raw_mode`, `tui/src/app/terminal.rs`)
  with no keyboard-enhancement flags pushed, so Ctrl+Z is
  delivered as a key event (`Char('z')` + CONTROL), not
  intercepted as SIGTSTP — raw mode turns ISIG off. The
  event loop skips only Release-kind events.
- **Redo keys are free too.** The codebase's matching
  shape is `Char('c' | 'C') if ctrl` — handlers accept
  both cases because terminals differ on whether SHIFT
  folds into the char. Ctrl+Shift+Z is therefore matched
  in both of its shapes: `Char('Z')` + CONTROL and
  `Char('z')` + CONTROL|SHIFT. Ctrl+Y has no Ctrl binding
  anywhere (`Char('y')` matches are the unmodified
  confirm key). Both are bound to redo.
- Dispatch order is unchanged: the find bar and the AI
  panel own keys while open (their text inputs get no
  undo in v1 — out of scope, below); edit-mode keys reach
  `handle_edit_key` otherwise.

## What was built (gev-editor / tui package only)

### The engine (`tui/src/edit.rs`)

Snapshot-based history on `EditState`:

- The undo unit is a **snapshot**: the buffer's full line
  set (text + Policy B endings ride in the `BufLine`s)
  plus cursor and selection anchor, captured BEFORE a
  mutation unit applies. Every text-mutating method
  records first — `insert_char`, `split`, `backspace`,
  `delete_forward`, `delete_selection` (which also
  covers cut), `delete_word_left` — and only when the
  mutation is certain to change text: a Backspace at the
  buffer start, a Delete at the end, a word-delete at
  the start record nothing (pinned).
- **Coalescing:** consecutive mutations of one run kind
  (Insert / Backspace / DeleteForward) merge into one
  unit when the next starts exactly where the previous
  sealed its cursor, with no selection in play. A cursor
  move, a different kind, a selection, an undo/redo or a
  save breaks the run. A typing burst is one undo; a
  split is always its own unit. Bracketed paste is one
  grouped unit however many insert/split calls it
  decomposes into (`begin/end_undo_group`, wired in
  `Model::handle_paste`).
- **Bounded:** both stacks cap at `UNDO_DEPTH = 100`
  units. A snapshot is one section's lines — a typical
  section (a few hundred lines) puts the whole history
  near 1 MB; a pathological 2,000-line section at ~50 B
  a line is ~100 KB a snapshot, ~10 MB worst case.
- **The disk anchor:** the state carries `on_disk` (the
  buffer content as of entry / last save) and
  `on_disk_saved` (whether that content was put there by
  a save in this session). `dirty` after an undo/redo is
  recomputed against `on_disk` — undoing back onto the
  saved/opened content is clean again, so Esc exits
  without the discard prompt (pinned).

### Crossing the save boundary

`EditState::undo`/`redo` return whether the step
**crossed**: the buffer started equal to the disk, the
disk content is a saved state, and the restore now
differs from it. The session layer (`undo_edit` /
`redo_edit` in `tui/src/app/edit_session.rs`) persists a
crossing step by calling `save_edit` itself — an undo
of a save is a guarded write through the exact Ctrl+S
path:

- the **hash guard** runs first: if the file changed on
  disk since the save, the write refuses, the reload
  offer appears, and nothing is force-written — the
  buffer keeps the restored text, dirty (pinned at
  integration level: external bytes survive untouched);
- on success the status names the act — `undone — saved`
  / `redone — saved` — rather than a plain `saved`;
- a non-crossing step touches only the buffer and never
  writes (pinned: redo in a never-saved session leaves
  the disk byte-identical; a post-save edit's undo lands
  back on the saved content with no write).

Stepping away from the **as-opened** content is
deliberately NOT a crossing (`on_disk_saved` is false
until a save): nothing was saved, so there is nothing
to un-save, and undo/redo in an unsaved session can
never write on their own.

Save-and-stay replaces the `EditState` wholesale, so the
fresh buffer **adopts the old buffer's stacks**
(`absorb_history`, called in `save_edit`) and marks its
entry content as the saved state. Coalescing resets at
the save. Exiting edit mode (or a reload) drops the
state and the history with it — the history lives for
one edit session on one section, across its saves.

### Surfacing

- Statuses: `undone` / `redone`, `undone — saved` /
  `redone — saved` on a crossing write, `nothing to
  undo` / `nothing to redo` when the stack is empty.
- `EDIT_HINT` is now `EDIT — Ctrl+S save · Ctrl+Z undo ·
  Esc exit`; the footer badges gain a `Ctrl+Z undo`
  badge (new `undo` id in `EDIT_HINTS` and in
  `theme::HINT_IDS`, so themes may rename/hide it like
  any other hint); the help page's edit block names
  Ctrl+Z and both redo keys (kept inside the 45-line
  budget by re-flowing the block, no line added);
  `docs/tui/THEME.md`'s quoted hint line updated to
  match. No golden files changed — the outline goldens
  do not cover help or footer text, and every footer/help
  pin passed unmodified except by the new content itself.

### Scope, deliberately

In v1 undo lives in the section editor's edit sessions —
the only place `EditState` exists. View mode has nothing
to undo. The AI panel's input line and the find bar get
no undo (they own their keys before edit dispatch, and
neither mutates the file). A create session's first save
closes edit mode (existing behaviour), so its history
ends there like any session exit.

## Tests

13 new, all in the tui package, all platform-independent:

- Engine (`edit::tests`): restore of text/cursor/Policy B
  endings across undo+redo; typing/backspace coalescing
  and the move-breaks-the-run pin; redo cleared by a new
  mutation; no-op keystrokes record nothing; the
  100-unit bound; paste grouping; the crossing report —
  only away from a saved state, via `absorb_history`.
- Session (`app::tests`): a typing burst undone and
  redone through the real key dispatch (both redo key
  shapes exercised); **undo after save restores the prior
  file bytes on disk exactly, redo rewrites them**;
  **undo of a save refuses on external change** (hash
  guard, reload offered, external bytes untouched,
  `n` keeps the restored buffer); a post-save edit's
  undo writes nothing; a paste is one unit; Esc after
  undoing back to clean exits without asking.

Counts, decomposed (Linux): rrg **259**, gev-editor
**564** (551 + 13), gev-ai **307**, gev-cli **145** —
grand total **1275** (baseline 1262). Expected Windows:
**1269** (baseline 1256 + the same 13; no platform-gated
code in this checkpoint). PTY smoke: **67/67** against
the rebuilt release binary. A dedicated undo smoke
scenario is DEFERRED: the harness's sessions are
AI-panel-shaped (stub servers, panel transcripts), an
edit/save/undo scenario does not fit that pattern
cheaply, and the behaviour is pinned through the real
key dispatch in-process instead.

Footprints (Linux release, measured at the baseline and
at this tip): gev-editor 53,655,800 → **53,665,344 B**
(+9,544 B); gev 9,420,728 B and rrg 44,583,168 B
unchanged (their packages were not touched).

## Jojo's manual checks (Windows)

1. Pull, rebuild. Open a file, Enter a section, type,
   Ctrl+Z — the burst goes at once; Ctrl+Shift+Z (and
   Ctrl+Y) bring it back.
2. Type, Ctrl+S, then Ctrl+Z — the status reads
   `undone — saved` and the file on disk is back to its
   pre-save bytes (check in Explorer / `git diff`);
   Ctrl+Y re-applies them.
3. Type, Ctrl+S, edit the file in another editor, then
   Ctrl+Z in gev-editor — the save is refused with the
   reload offer, and the other editor's bytes are
   untouched.
4. Expected Windows test total: **1269**.
