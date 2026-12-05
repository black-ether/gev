# rrg TUI — Step 0 Plan: view-only, simple, clickable

Status: **plan for review — no implementation yet.** Revised 2026-12-03 per
Jojo's direction: colouring moved to Step 0.5; Step 0 is "make it work
first"; the view runs **inline** (no new window, no full-screen takeover)
and mirrors the **current CLI view** as closely as possible.
Branch: `feature/tui-viewer`, based on `origin/fix/structural-reliability` @ `22e451e`.
Working name for the binary: `rrg-view`.

## Goal

Open one source file and see rrg's folded outline instead of the raw text:
sections start collapsed, a click (or a key) expands a section to reveal its
body lines and child sections. Progressive disclosure as the primary reading
mode — the outline *is* the document. Step 0 is plain text: structure and
interaction only, no syntax colouring.

## Display mode — inline, not full-screen

The view must not start a new window or dominate the whole terminal screen.

- **No alternate screen.** The viewer renders into an **inline viewport**
  (ratatui's `Viewport::Inline`) anchored at the current cursor position,
  inside the terminal's normal scrollback.
- Height is content-adaptive: as tall as the visible rows need, up to a cap
  (default: at most ~80% of the terminal height); longer content scrolls
  inside the region.
- On quit, the final frame stays in the scrollback above the shell prompt —
  the session looks like the outline was printed there, because visually it
  was. The user's scrollback and shell history are never wiped.

## Look — as close to the current CLI view as possible

The collapsed view must be the CLI's own output, made live:

- Collapsed rows are **byte-identical to what `rrg <file>` prints today** —
  same section numbers, indentation, header text and markers. Step 0's first
  implementation task is to inventory the existing renderer's exact line
  formats and reuse them (call the existing rendering code where it can be
  reused; mirror it exactly where it can't), not to design a new look.
- Expanded body lines follow the CLI's existing line-display format (the
  `line` view's gutter/numbering conventions) so an expanded section reads
  like something rrg already prints.
- The only additions to the familiar output are interaction affordances that
  don't change the text itself: the selected row is highlighted (reverse
  video), and expanded/collapsed state is shown by the presence of body
  lines plus the CLI's existing markers where it has them.

## Non-goals (Step 0)

- No syntax colouring (Step 0.5).
- No editing of any kind (double-click is reserved for a later step's edit
  mode; in Step 0 it behaves like a single click).
- No file tree, no multiple files, no search, no configuration.
- No changes to rrg's parser, Section model, renderer, or CLI.
- No use of the extraction modules yet (Markdown/comment lenses are a
  natural later step; the representations stay distinct, with rrg's native
  Section tree as the Step 0 outline provider behind the view model).

## Where the code lives

A standalone crate in `tui/` with its own `Cargo.toml`, depending on the
rrg library by path (`rrg = { path = ".." }`). Not a workspace member;
**zero pre-existing files modified** — rrg's own build, binary, and
dependency pins are untouched, and the prototype can be deleted by removing
one directory. New dependencies (tui crate only, pinned exactly, following
the repo's DECISION.md convention): `ratatui`, `crossterm`.

## Architecture

Hand-rolled Elm-style loop on ratatui — a `Model`, an `update(msg)`
function, and a `draw(frame)` function. No TUI framework dependency: the
state is small, and ratatui's immediate-mode rendering gives direct control
over visible-rows-only drawing.

**View model.** Built from `&[Section]` (kind, description,
`start_line`/`end_line`, `children`, `members`) plus the file's source
lines. A row is either a section header (depth + index path + expanded
flag) or a body line (line number) of an expanded section. Fold state is a
set of expanded index paths; the visible-row list is recomputed from tree
+ fold state on every change — one source of truth, cheap at these sizes.

**Coordinates.** Step 0 works entirely in line coordinates (body lines are
sliced from the in-memory file lines by section line ranges), so the open
normalized-vs-original byte-coordinate question does not block it.

## Interactions

| Input | Action |
| --- | --- |
| Click section header | Toggle expand/collapse |
| Click body line | Move selection |
| Mouse wheel | Scroll within the inline region |
| ↑ / ↓ | Move selection |
| Enter or → | Expand selected section |
| ← | Collapse selected section |
| PgUp / PgDn, g / G | Page / jump |
| q | Quit (final frame remains in scrollback; terminal state restored) |

Every mouse action has a keyboard equivalent; nothing is mouse-only.

## Acceptance criteria (Step 0)

1. `rrg-view <file>` runs **inline**: no alternate screen, no window; after
   quitting, the shell prompt returns below the final frame and prior
   scrollback is intact.
2. The collapsed view's rows are **byte-identical** to the current CLI's
   output for the same file (diff-tested against `rrg <file>`).
3. Clicking (or Enter on) a section expands it in place: body lines and
   child headers appear in source order with the CLI's line-number format.
4. Region height adapts to content up to the cap; wheel and keyboard
   scrolling work on a file much larger than the region (test: pp.ps1,
   ~3,000 lines).
5. Quit restores the terminal cleanly on both the happy path and an
   induced error.
6. The row model (tree + fold state → visible rows) and the CLI-parity
   formatting are covered by unit tests that run without a terminal.

## Step 0.5 — colouring (separate, after Step 0 works)

Syntax highlighting of the visible body lines, inside the same inline
view: tree-sitter highlight queries for the file's language, reusing the
grammar crates rrg already pins at the same versions; only visible rows
are highlighted; languages without an available query fall back to the
Step 0 plain rendering. One default colour scheme. Acceptance: Step 0's
criteria unchanged, plus highlighted rendering for at least Rust, Go,
Python (and PowerShell where the query situation allows), verified by
snapshot tests of styled spans for fixture files.

## Risks and unknowns

- Inline-viewport mouse handling is the least standardised part: click and
  wheel events inside the region are reported by crossterm, but behaviour
  under tmux and Windows Terminal varies — the keyboard path is the
  guarantee, and a manual check on Jojo's Windows machine is part of
  acceptance for the clickable requirement.
- Reusing the CLI's exact line formats may require small refactors *inside
  the tui crate* (copying format logic) if the library doesn't expose the
  renderer's pieces — the parity diff test (criterion 2) is what keeps
  this honest either way. If parity proves impossible without touching the
  existing renderer, that gets reported before any existing file is
  modified.
- Very large files: rendering is bounded by visible rows; parse cost is
  rrg's existing, already-measured cost.

## Size estimate

Step 0: roughly 450–700 lines including tests (estimate, not a
commitment) — smaller than the original sketch because colouring moved
out. Step 0.5 estimated separately when Step 0 lands.

## Addendum — 2026-12-04: TUI display defaults diverge from the CLI

Jojo's decision (2026-12-04): the TUI no longer aims for byte-parity
with the CLI's text rendering. Its display defaults are its own:

- Section header rows show the section's exact start line,
  right-aligned in a line-number column whose width is the digit
  count of the file's total line count (one stable column for the
  whole file), instead of the CLI's `L<start>-<end>` range.
- Comments are shown by default: the TUI calls the library
  pipeline with its own `OutlineOptions` (`show_comments: true`,
  `standalone_comments: false`, everything else at the CLI
  defaults), so attached doc comments appear as trailing
  annotations and unattached comment blocks appear as their own
  `comment` sections.

The CLI is unchanged (its renderer, including `range_str`, keeps
the range format), and CLI byte-parity tests are retired in
favour of TUI golden tests (`tui/tests/golden.rs`) that pin the
TUI's own `--dump` format.

A further TUI-only display rule (2026-12-04, revised the same
day): the root level is truthful to the source. Body lines
render only inside an expanded section, and the root level is
not a section, so lines outside every top-level section —
blank or not, before the first section, between sections, or
after the last one — would otherwise never appear. Instead the
root behaves as a section that is always open: by default
every such line is a root line row in the body-line format
(`{num}   | {text}` — blank marker slot in the gutter —
numbered, with highlight spans like a body
line). The root view therefore shows the whole file's line
numbers with no gaps. The earlier design — one unnumbered
blank separator row per root gap containing a blank line — was
tried and superseded by Jojo's truthful-root design (an
unnumbered blank reads as decoration, not as a line). The
pre-separator compact root (sections only, no gap rows at all)
remains available as the `--compact` startup flag and the live
`c` key toggle; `--dump` respects the mode. Compact affects
only root line rows; sub-level body lines are identical in both
modes. Root line rows have no owner section: they are normal
navigable rows for ↑/↓/selection, and Enter/←/→ on them are
no-ops.

Section header rows also carry a fold marker: a single
character in the gutter, between the line number and the `|`
(`{num} ▶ | {indent}{description}`): `▶` when the section is
foldable (expanding it would reveal child sections or body
lines) and collapsed, `▼` when expanded; a section that
expansion adds nothing for gets a space in the slot. Body rows
and root line rows carry the blank slot, so the `|` stays in
one aligned column on every row. The marker lives in the
gutter so the content area after the `|` — the depth indent
and the text — is byte-identical to the pre-marker layout (an
earlier revision put a two-character marker field in the
content area, after the `|`; Jojo found it messed up the
indentation, so it moved). The marker is display text (it
appears in `--dump` and the goldens); header colour spans
start past the whole gutter prefix, marker included. All of
this is TUI-only: the CLI's output, the library, and the
section tree do not change.

## Later steps (not this plan)

Step 1 candidate: section-scoped editing (double-click a section to edit
its lines in place, splice back by line range, re-parse). Step 2
candidate: alternate outline providers from the extraction modules
(Markdown headings, comment candidates) behind the same view model.

## Addendum — 2026-12-04: Step 1 (section-scoped editing) as built

Step 1 is built, per Jojo's decisions of 2026-12-04 (recorded in the
Step 1 plan). Where the sketch above and the built behaviour differ,
the built behaviour is what the code does:

- **Entry is Enter only.** The sketch's double-click entry was
  superseded: Enter on a section title opens that section for editing
  (and expands it); on a body line it opens the owning section with
  the cursor on that line; on a root gap line it opens the section
  above the gap (trailing ownership); on the file-start gap it does
  nothing. There is no mouse edit-entry in v1 — clicking a title still
  just toggles folding. → keeps expand, ← keeps collapse.
- **Scope: any section is editable**, comment sections included — a
  section's full line range as plain text (its children's lines ride
  inside the buffer).
- **Buffer = the section's range plus its trailing blank gap** (blank
  lines after the section, up to the next section's start). The gap
  before the first section is unowned in v1.
- **Line endings are Policy B**: untouched lines keep their exact
  bytes, an edited line keeps the ending it had, a split/new line
  takes the file's dominant ending (falling back to the line above,
  then LF). Open-edit-save with no changes is byte-identical on disk,
  for LF, CRLF, BOM, mixed-ending and no-final-newline files alike.
- **Ctrl+S saves and stays in edit mode.** The save first re-reads
  the file and compares its FNV-1a hash with the hash captured at
  open / last save: a mismatch refuses the write (the buffer is
  never written over an external change) and offers a reload —
  `y` reloads from disk and discards the edits, `n`/Esc (or any
  other key) returns to editing with the buffer intact. A passing
  save splices the buffer into the recorded range, reconstructs the
  bytes, and writes **in place** (truncate + write, never temp-file
  + rename, so mode/ownership and symlinks are preserved), then
  re-parses and rebuilds the tree, restoring expansion by index-path
  where paths still resolve. If the edited section's path still
  resolves, editing continues on a fresh buffer over its new range
  with the dirty flag cleared (status `saved`); if it no longer
  resolves, the file is still saved and edit mode closes with a
  notice saying so.
- **Read-only gate at entry**: writability is probed when Enter is
  pressed; a non-writable file gets a `[read-only]` header badge and
  edit mode is refused, rather than failing at Ctrl+S.
- **Esc leaves edit mode**, asking first when the buffer is dirty
  since the last save; **Ctrl+C inside edit mode runs the same
  discard flow** (it does not quit the viewer).
- The editor is hand-rolled and minimal: type to insert, Enter
  splits, Backspace/Delete join and delete, arrows/Home/End move.
  No mouse selection, no undo stack — Esc is the undo.

Deferred, by Jojo's decisions: **live re-highlighting and live
renumbering go to Step 1.5** (v1 renders the buffer with the at-open
highlight spans, accepting drift on edited lines, and rows below the
buffer keep their pre-save numbers until the save re-parse rebuilds
everything); **file creation goes to Step 2/3** (the save path's
line-space splice + byte reconstruction is the writing machinery a
create flow will reuse).

## Addendum — 2026-12-04: Step 1.5 (live feedback in edit mode) as built

Step 1.5 is built, and the two items deferred from Step 1 above are
no longer deferred:

- **Live re-highlighting (Feature 1, commit `123f107`).** The buffer
  renders through the `SpanProvider` seam in `edit.rs`: a
  `LiveHighlights` provider splices the buffer into the model's full
  line set, re-runs the whole-file highlight engine over the spliced
  text (never the fragment alone, so context-dependent colour —
  a comment or string opened on one line colouring the next — is
  right), and serves the buffer's spans sliced out by line offset.
  Refreshes run on a 125 ms debounce after the last edit, off the
  keystroke path (the event loop polls with the remaining interval
  only while a refresh is pending); languages with no grammar keep
  their previous spans and editing is never disturbed.
- **Live renumbering (Feature 2).** While an edit session is open,
  rows below the buffer — body rows, root-line rows, and section
  header rows alike — display their line numbers shifted by the
  live delta (the buffer's current line count minus its original
  line count at entry, trailing-gap lines included in both). Rows
  above the buffer and the buffer's own lines (already numbered
  absolutely from the section start) are unchanged; stored ranges
  and row line numbers stay pre-edit until the save re-parse takes
  over with true numbers, and discarding the buffer snaps the
  displayed numbers back to the originals. The gutter width derives
  from the live would-be total (original total + delta), so the
  column stays stable across a digit boundary. Renumbering is
  display-only inside an edit session: view-mode rendering and
  `--dump` output are unchanged.

## Addendum — 2026-12-04: Step 2 (file creation) as built

Step 2 is built, in three stages: the `new` invocation and the
create session (Stage 1, commit `946170c`), the first save
(Stage 2, commit `629e43a`), and the PTY end-to-end smoke plus
this addendum (Stage 3, this commit). The design note is
`~/workspace/rrg-step2-plan.md`; what shipped:

- **Invocation: `rrg-view new <path>`, subcommand required**
  (Jojo's decision, 2026-12-04: a bare path always means
  view/edit an existing file, so a typo'd name can never
  silently become a creation session). A filename is just a
  path with no directory part — no path means the current
  directory. `new` on a path that already exists does not
  overwrite or error: it opens the existing file normally, in
  view mode. Creation is only ever for absent files.
- **The create session** opens directly in edit mode on an
  empty buffer — one empty line, cursor at the top, no
  outline; the whole future file is the buffer (the
  degenerate whole-file case of the Step 1 editor, over the
  same buffer/cursor/ending machinery, unchanged). The header
  shows the target path as given plus a `[new file]` badge.
  Live highlighting works from the first keystroke: the
  extension drives language detection exactly as the existing
  pipeline detects it, and Step 1.5's live provider highlights
  the buffer (for a new file the "file text" is just the
  buffer); an unknown or missing extension is generic and
  plain, still fully editable — any file type can be created,
  nothing gates creation on type. New lines take the
  OS-conventional ending (CRLF on Windows, LF elsewhere), no
  BOM, final newline exactly as typed. Leaving a create
  session — Esc's discard confirmation on a dirty buffer, or
  a clean Esc — ends the viewer (there is no view to return
  to) and leaves **no file on disk**: discarding a creation
  costs nothing.
- **The first save (Ctrl+S)** is guarded by an absent
  baseline, the mirror of Step 1's hash guard. If the target
  exists on disk at save time (checked with
  `symlink_metadata`, so even a dangling symlink counts), the
  save refuses, writes nothing, and offers the same reload
  choice as Step 1's guard — with the create-session reading
  recorded here: the status reads `file now exists on disk —
  save refused · y = open existing file & discard buffer ·
  n/Esc = keep editing`, and `y` means abandoning the create
  buffer and opening the now-existing file as an ordinary
  view session (status `opened the existing file — create
  buffer discarded`); any other key dismisses the refusal and
  keeps editing the unsaved buffer. **The parent directory
  must exist**: a missing parent fails the save with a status
  naming the directory (`save failed: parent directory does
  not exist: …`), buffer intact, and no directories are ever
  created. On success the buffer's bytes are written in place
  (the same `fs::write` as Step 1), the just-written file is
  re-loaded through the normal load path — real `RawFile`
  facts and all — and the session lands in **view mode** on
  the new outline with status `created` (it does not stay in
  edit mode: the edited unit, the whole file, has dissolved
  into structure). From there, editing is ordinary section
  editing, identical to a pre-existing file.
- **Bars.** TUI suite 136/136, main package 233/233, golden
  fixtures byte-unchanged (view mode is untouched). New PTY
  smoke `pty_create_smoke.py` (in `~/workspace/rrg-tui-screenshots/`,
  alongside the earlier smokes): 25/25 — create + save with
  exact typed bytes and the view-mode landing, live colour in
  the create buffer, the discard flow (no file afterwards),
  the absent-baseline guard (refusal visible, external bytes
  unchanged, dismiss-and-discard), and the missing-parent
  failure naming the directory. All pre-existing PTY smokes
  re-run green at their established counts: truthful/compact
  14/14, arrow 13/13, comments 8/8, edit 14/14, edit-live
  11/11, edit-renumber 13/13.

## Addendum — 2026-12-04: Long-line handling as built

Long lines are handled in two features, one per mode. Both
are display-only: the model's row text, `--dump` output and
the golden fixtures are byte-unchanged by either.

- **Feature 1 — soft wrap in EDIT mode** (commit `8831715`).
  A buffer line wider than the space the layout leaves for
  its text breaks into continuation rows: the first segment
  carries the line's gutter (number, marker slot, `|`,
  indent), continuations repeat the indent under a blank
  gutter, and the text continues at the same left column.
  Segmentation is over the tab-expanded text, by display
  columns, breaking mid-word when a token has no break
  point. The cursor is always visible — selection and the
  terminal cursor sit on the wrap segment the buffer cursor
  is on — and ↑/↓ move by DISPLAY rows (with a goal column),
  not by buffer lines. Wrapping follows the terminal's
  current width and re-flows on resize; with no width known
  (or no room) a line renders as a single segment, as
  before. A save writes the buffer lines byte-exact: wrap
  never reaches the disk.
- **Feature 2 — clip marker in VIEW mode** (this commit).
  View mode still renders one model row per screen row, but
  a row that would be clipped at the frame width now shows
  `…` in its last visible cell, replacing the final glyph —
  the same glyph `--dump` uses for truncated descriptions —
  so truncation is visible instead of silent. It applies to
  every view-mode row kind (section headers, body rows,
  root-line rows, the file header) and only in view mode:
  an edit session's rows are untouched (Feature 1's wrap
  covers its buffer). The boundary is exact: a row that
  fits, or fills the width exactly, gets no marker; one
  cell over gets the marker. Widths are terminal display
  widths (`unicode-width`, pinned to the version ratatui
  itself resolves to, so the marker's math agrees with the
  renderer's clipping): a multi-byte or wide glyph is never
  split — a wide glyph that would straddle the boundary is
  dropped whole and the gap padded, so the marker always
  lands exactly in the last cell. Highlight spans are
  clamped to the kept prefix; the marker itself is
  unstyled. The logic is one function (`with_clip_marker`
  in `tui/src/app.rs`) applied in `draw` to a borrowed-or-
  cloned row — the model is never mutated.
- **Not built:** full soft wrap in VIEW mode remains a
  possible later step. It was not needed to make
  truncation honest (the marker does that at a fraction of
  the complexity), and view mode's one-row-per-line
  mapping — which scrolling, selection and the fold arrows
  all count on — stays intact until someone decides the
  wrap is worth reworking them for.
- **Bars.** TUI suite 151/151 (144 existing + 7 new unit
  tests for the marker: fits → no marker, exactly at width
  → no marker, one over → marker as the last visible cell,
  header / body / root-line rows, wide-glyph boundary, span
  clamping), main package 233/233, golden fixtures
  byte-unchanged. New PTY smoke `pty_clip_marker_smoke.py`:
  13/13 — at 40 columns a long header row and a long body
  row each end with `…` in the last cell and the clipped
  line occupies one screen row; at 120 columns the same
  lines show in full with no marker anywhere. All
  pre-existing PTY smokes re-run green at their established
  counts: truthful/compact 14/14, arrow 13/13, comments 8/8,
  edit 14/14, edit-live 11/11, edit-renumber 13/13, create
  25/25, edit-wrap 19/19.

## Addendum — 2026-12-04: Editing fine-tuning, item 1 — text selection as built

The edit buffer gains standard text selection (Jojo's
editing fine-tuning, item 1). The model is an **anchor**
(the fixed end, a buffer line + CHAR column) plus the
**cursor** (the active end) on `EditState`; the selection
is the normalized range between them, and it is empty
when the anchor is unset or sits exactly on the cursor.

- **Extending.** Shift+←/→ move the active end by chars,
  CROSSING line boundaries (the plain arrows never cross);
  Shift+↑/↓ move it by DISPLAY rows — the same wrap-aware
  movement as the plain keys, so a selection stretches
  correctly across wrapped segments; Shift+Home/End extend
  to the logical line's start/end. Selection movement is
  not a text mutation: it never sets `dirty` and never
  bumps the buffer version, so the live re-highlight
  debounce is never triggered by selecting.
- **Collapsing (pinned).** A plain ← with a selection
  lands the cursor on the selection's START edge and moves
  no further; a plain → lands it on the END edge. Plain
  ↑/↓ (and Home/End) collapse-then-move: the anchor clears
  with the cursor at its active end, and the move then
  happens. Any plain move clears the anchor.
- **Operations.** Typing a character replaces the
  selection (delete the range, insert — one version bump
  for the whole replace); Enter replaces, then splits;
  Backspace/Delete with a selection delete the WHOLE
  range, not one char. A multi-line range delete merges
  the first line's head with the last line's tail, and the
  merged line takes the LAST line's ending — the buffer's
  usual join rule, so a CRLF/LF-mixed buffer keeps the
  ending that followed the tail.
- **Rendering.** The selection is an overlay: each edit
  segment row carries its slice of the range as
  `Row::reversed` (raw char range → tab-expanded, sliced
  at wrap boundaries like the highlight spans), and
  `row_line` adds REVERSED over exactly those cells,
  whatever group style they already carry. Buffer text
  and highlight spans are untouched. While a selection is
  active, the whole-row reversal of the cursor's row
  steps aside — the reversed cells are exactly the
  selected ones, with the terminal cursor at the active
  end. Entering edit mode starts with no selection; a
  save's buffer refresh clears it (the fresh `EditState`
  has no anchor), as does Esc/discard. The mouse stays
  ignored while editing. Create sessions behave
  identically (same `EditState`).
- **Bars.** TUI suite 165/165 (151 existing + 14 new:
  extension within/across lines, extension across a wrap,
  Home/End extension, type-to-replace single- and
  multi-line with the merged-ending check, whole-range
  Backspace/Delete, the pinned collapse rules, overlay
  ranges on rendered rows incl. across a wrap, a
  `row_line` run-level check, and two app-level flows —
  Shift+arrows through real key handling with a byte-exact
  save, and a selection surviving nothing across a save).
  Main package 233/233, golden fixtures byte-unchanged.
  New PTY smoke `pty_edit_select_smoke.py`: 23/23 — real
  xterm Shift+arrow sequences select chars (pyte cells
  reversed on exactly the selected chars, neighbours and
  other rows plain), typing replaces, Ctrl+S is byte-exact;
  then a Shift+Down + Shift+End multi-line selection is
  Backspace-deleted and saved byte-exact. All pre-existing
  PTY smokes re-run green at their established counts
  (truthful/compact 14, arrow 13, comments 8, edit 14,
  edit-live 11, edit-renumber 13, create 25, edit-wrap 19,
  clip-marker 13).

## Addendum — 2026-12-04: Editing fine-tuning, item 2 — word operations as built

The edit buffer gains word operations (Jojo's editing
fine-tuning, item 2), built on item 1's anchor + cursor
selection model. Positions are buffer (line, CHAR
column) throughout, and the word-boundary model is
VS Code-style stops over three character classes:
**Word** = alphanumeric or `_`; **Punct** = non-word
non-whitespace; **Space** = whitespace. A "run" is a
maximal run of one class on the buffer's char stream,
where line boundaries are transparent — a run may span
lines, and an empty line is crossed, never a stop.

- **Word-left target.** Skip any Space run immediately
  before the cursor, then skip the run of the class
  (Word or Punct) now before the cursor — land on that
  run's start. Mid-word this is the word's start; just
  after a word, its start; after spaces following a
  word, that word's start (the spaces are consumed). At
  a line start the walk continues into the previous
  line's last run; at the buffer start it is a no-op.
- **Word-right target.** Skip any Space run immediately
  ahead of the cursor, then skip the run of the class
  now ahead of it — land on that run's END. From a
  word's start one press moves/selects exactly that
  word; repeated presses advance word by word. At a
  line end the walk continues into the next line; at
  the buffer end it is a no-op.
- **The documented example** (pinned by the semantics
  table in `edit.rs` tests): on `foo  bar_baz.qux()`
  (`foo` 0..3, spaces 3..5, `bar_baz` 5..12 — the `_`
  is a Word char — `.` 12..13 Punct, `qux` 13..16,
  `()` 16..18, one Punct run), word-right from col 0
  walks the stops 3, 12, 13, 16, 18; word-left from
  col 18 walks the starts 16, 13, 12, 5, 0.
- **Bindings** (edit mode only). Ctrl+←/→ move the
  cursor to the word target, collapsing any selection
  (the anchor clears; the target is computed from the
  cursor, the active end — the same convention as every
  plain move). Ctrl+Shift+←/→ extend/shrink the
  selection's active end to the word target through
  item 1's anchor machinery (the first extension pins
  the anchor; the active end may cross it, flipping the
  normalized range). Ctrl+Backspace deletes from the
  cursor back to the word-left target through the same
  `delete_range` a selection delete uses, so a
  cross-line delete merges head and tail with the LAST
  line's ending; with an active selection, Ctrl+
  Backspace deletes the SELECTION instead.
- **Ctrl+Backspace delivery.** The binding is on what
  crossterm reports as `KeyCode::Backspace` with the
  CONTROL modifier (e.g. the kitty CSI-u form
  `ESC [ 127 ; 5 u`, which crossterm parses into exactly
  that). Many terminals instead deliver Ctrl+Backspace
  as the raw byte 0x08, which crossterm reports as
  `Char('h')` + CONTROL; that form is deliberately NOT
  bound (Ctrl+H is not silently claimed), so on such a
  terminal Ctrl+Backspace is inert in edit mode —
  verified by PTY probe (0x08 leaves the buffer
  untouched; the CSI-u form word-deletes).
- **Dirty/version.** A word delete is one text
  mutation (one dirty flag, one version bump, folded
  with the selection delete when it consumes one);
  word movement and word-wise selection changes are
  pure selection state — no dirty, no version bump, so
  the live re-highlight debounce is never triggered by
  moving by words.
- **Bars.** TUI suite 175/175 (165 existing + 10 new:
  the left/right semantics tables on the documented
  example incl. both full stop walks, cross-line
  targets incl. empty-line crossing and buffer
  extremes, Ctrl+Backspace to the exact target, its
  cross-line merged-ending case, Ctrl+Backspace with a
  selection, Ctrl+Shift+→ selecting exactly one word
  then advancing word by word, Ctrl+Shift+← shrinking
  back across the anchor, plain Ctrl+arrows collapsing
  a selection, and one app-level flow through real key
  handling with a byte-exact save). Main package
  233/233, golden fixtures byte-unchanged. New PTY
  smoke `pty_edit_word_smoke.py`: 23/23 — real
  Ctrl+Shift+arrow sequences (`ESC [ 1 ; 6 C/D`) select
  exactly one word, extend and shrink word by word
  (pyte cells reversed on exactly the selected chars),
  plain Ctrl+→ collapses, Ctrl+Backspace in the CSI-u
  form deletes word by word, Ctrl+S is byte-exact. All
  pre-existing PTY smokes re-run green at their
  established counts (truthful/compact 14, arrow 13,
  comments 8, edit 14, edit-live 11, edit-renumber 13,
  create 25, edit-wrap 19, clip-marker 13, edit-select
  23).

## Addendum — 2026-12-04: Editing fine-tuning, item 3 — mouse support as built

Edit mode gains the mouse (Jojo's editing fine-tuning,
item 3), lifting Step 1's "mouse ignored while editing"
rule. View-mode mouse behaviour is unchanged, and the
same handling serves a Step 2 create session (its
whole-file buffer is the edit block). Crossterm mouse
capture was already enabled app-wide; what is new is
the edit-mode handling of press / drag / release.

- **Cell→position mapping.** `EditState::
  position_at_display` is the inverse of the render
  mapping, in the same coordinates the cursor mapping
  returns (prefix chars + segment offset): the
  gutter/indent prefix is accounted for (a cell inside
  it lands on the segment's start), tab expansion (a
  cell inside a tab's expansion lands just past the
  tab — the established `expanded_pos_to_char` rule),
  and wrap segmentation (a continuation row maps into
  the same logical line at its segment's offset). A
  cell past a line's last character clamps to that
  line's end; a row below the block's last display row
  clamps to the buffer's end position. Every char
  position round-trips through the mapping (pinned by
  test).
- **Press.** A left press inside the edit block places
  the cursor at the mapped position, collapsing any
  selection. Presses on the file-header row, the status
  line, rows outside the block (the surrounding outline
  stays inert — edit mode never folds), or outside the
  viewport are ignored; a press in blank viewport space
  below the last model row lands on the buffer's end.
  While a discard/reload confirmation is pending, the
  mouse is ignored entirely, as the keyboard is
  swallowed by the prompt. Drag state is cleared by
  anything that ends or refreshes the session (exit,
  reload, save), so a stale drag can never act on a
  buffer it did not start in.
- **Drag.** The press position is the anchor; the
  active end follows the pointer through item 1's
  selection overlay, across lines and wrap boundaries.
  A drag that strays over surrounding outline rows
  clamps to the nearest block row. **Edge auto-scroll
  is event-driven, one display row per drag event**:
  an event reported above the viewport scrolls up one
  row and targets the first visible row; one reported
  below the viewport (including over the status line)
  scrolls down one row and targets the last visible
  row. There is no timer — a pointer held still at the
  edge does not keep scrolling. The release ends the
  drag; a drag event with no press behind it is a
  no-op.
- **Double-click.** A second press on the same cell
  within ~350 ms (edit mode keeps its own cell-keyed
  click record; view mode's row-keyed one is separate)
  selects the maximal same-class run on the clicked
  line — the item 2 classes (Word / Punct / Space)
  applied line-locally, so a word, a punctuation run,
  and a whitespace run each select as one run. (The
  word *targets* walk across lines; a double-click
  selects what is under the pointer on its line.)
  Dragging after a double-click extends word-wise from
  that run. Typing over a mouse-made selection replaces
  it, as over any selection.
- **Wheel.** Unchanged from Step 1: it scrolls the
  viewport by three display rows in both modes, and in
  edit mode it moves neither the cursor nor the
  selection (now pinned by a test).
- **Dirty/version.** Mouse gestures are selection
  state, exactly like Shift+arrow movement: no dirty
  flag, no version bump, no re-highlight.
- **Found on the way (pre-existing, fixed here).** The
  wrap segment renderer in `tui/src/model.rs` formed
  its rebased span/selection tuples eagerly, so a span
  lying entirely before a later wrap segment subtracted
  past zero — a panic in debug builds, silently wrapped
  arithmetic in release. The offsets are now computed
  only for a non-empty clamped range. The new
  wrap-drag test (a highlighted line whose first span
  ends before the second segment) is its regression
  cover.
- **Bars.** TUI suite 188/188 (175 existing + 13 new:
  the mapping on plain, tabbed and wrapped lines incl.
  the round-trip over every char position; run
  selection for word/punct/space; app-level click-place
  + collapse + byte-exact save, off-block/status/below-
  content presses, drag across lines and across a wrap
  boundary, release ending the drag, double-click word
  and punct-run selection, wheel scrolling without
  cursor movement, edge auto-scroll in both directions,
  and a create-session click). Main package 233/233,
  golden fixtures byte-unchanged. New PTY smoke
  `pty_edit_mouse_smoke.py`: 19/19 — real SGR mouse
  sequences click into a line (pyte cursor on the exact
  display column, typing lands there), drag-select
  (reversed cells on exactly the range), double-click a
  word (reversed cells on exactly the word), Ctrl+S
  byte-exact. All pre-existing PTY smokes re-run green
  at their established counts (truthful/compact 14,
  arrow 13, comments 8, edit 14, edit-live 11,
  edit-renumber 13, create 25, edit-wrap 19,
  clip-marker 13, edit-select 23, edit-word 23).

## Addendum — 2026-12-04: Editing fine-tuning, item 4 — clipboard as built

Edit mode gains clipboard copy and cut (Jojo's editing
fine-tuning, item 4, refined binding scheme). The
mechanism is **OSC 52**: copy/cut hand the selected text
to the terminal as `ESC ] 52 ; c ; <base64> BEL`, and
the terminal sets the system clipboard. The base64
encoder is hand-rolled in the TUI crate (`clipboard.rs`,
about thirty lines, standard vectors pinned by tests) —
no new dependency. OSC 52 is **fire-and-forget**: the
terminal sends no acknowledgement, so the viewer can
report that it emitted the sequence, never that a
clipboard read-back succeeded; a terminal that ignores
OSC 52 simply keeps its old clipboard. The sequence is
emitted by the event loop only, after `Terminal::draw`
has completed and flushed the frame, on the same
stdout, and flushed there — a key handler records the
payload and never writes to the terminal itself, so the
sequence cannot interleave with a ratatui frame.

- **Bindings, edit mode.** Ctrl+C **copies** the active
  selection: buffer, dirty flag, version, cursor, and
  the selection itself are all untouched, and editing
  continues. Ctrl+X **cuts**: it records the same exact
  payload, then deletes the selection through the
  ordinary selection-deletion path as exactly one
  dirty/version mutation. Success shows `copied N chars`
  or `cut N chars` in the status line (N is the payload's
  character count). With **no selection**, copy and cut
  are explicit no-ops with the status `nothing selected`:
  nothing is emitted and no line is copied by guessing
  (the VS Code copy-the-line behaviour was deliberately
  not adopted). **Esc remains the discard/exit path**;
  Ctrl+C no longer discards. While a discard or reload
  confirmation is pending, Ctrl+C and Ctrl+X are inert —
  in particular they never count as the reload offer's
  generic "any other key" dismissal.
- **Payload bytes.** The payload is built from the
  buffer representation (`EditState::selected_text`):
  the first/last lines are clipped to the selection
  range, and every covered line before the end line
  contributes **its own ending** (LF, CRLF, or CR from
  the per-line ending model). A selection ending at the
  next line's first column therefore includes that line
  break in the line's own form; no trailing ending is
  invented when the selection stops inside a line.
- **Paste.** Ctrl+V / terminal paste are unchanged:
  text the terminal delivers as ordinary input inserts
  as before. A crossterm bracketed-paste `Event::Paste`,
  when one is delivered, is now handled explicitly
  instead of falling through the event loop's catch-all:
  its text inserts through the ordinary insert/split
  paths (LF, CRLF, and lone CR each split once), ignored
  outside edit mode and while a confirmation is pending.
- **Bindings, view mode.** **Esc now quits**, backing
  out of the viewer exactly like `q` (the final frame
  stays in scrollback, as always). **Ctrl+C no longer
  quits**: it is a deliberate no-op in view mode, and
  specifically must not fall through to the plain-`c`
  compact toggle. Copying a section's text from view
  mode was explicitly left out of this item.
- **Create sessions** behave identically (same
  `EditState`, same handlers); clipboard operations
  never write the not-yet-created file.
- **Bars.** TUI suite 199/199 (188 existing + 11 new:
  base64/OSC 52 vectors, payload construction on a
  mixed-ending buffer, cut-as-one-mutation, copy
  preserving buffer/dirty/selection, no-selection
  no-ops, view-mode Esc/Ctrl+C, both confirmations'
  inertness, a create-session flow, and bracketed-paste
  insertion), main package 233/233, golden fixtures
  byte-unchanged. New PTY smoke
  `pty_edit_clipboard_smoke.py`: 15/15 — real Ctrl+C /
  Ctrl+X bytes produce the exact OSC 52 sequence in the
  raw output (its payload decodes to the selected text),
  the cut saves byte-exact, and Esc in view mode exits
  the app. No pre-existing PTY harness used Ctrl+C as
  an exit key, so none needed migration; all re-run
  green at their established counts (truthful/compact
  14, arrow 13, comments 8, edit 14, edit-live 11,
  edit-renumber 13, create 25, edit-wrap 19,
  clip-marker 13, edit-select 23, edit-word 23,
  edit-mouse 19).

## Addendum — 2026-12-04: Defect fix — headers whose decl line's whitespace differs from the description now colour

Jojo reported (twice) that Python `class`/`def` section
headers render with no colour while root lines and body
lines colour normally. Reproduced at the cell level (PTY +
pyte) on his `order_service.py`: every class/def header in
the file was plain. Mechanism: the library stores a
section's description as the declaration line's
whitespace-normalized form, and `fragment_spans` located
that line by the same normalized equality — but then
demanded the trimmed source line start with the description
*verbatim*. Any internal whitespace run the normalization
had collapsed (an aligned trailing comment:
`class Item:  # [L1] class` vs description
`class Item: # [L1] class`; a double space inside a
signature) failed that second check and the fragment's
spans were discarded. Files whose decl lines are already
single-spaced (the Step 0.25 corpus) were unaffected, which
is why an earlier probe concluded — wrongly, for Jojo's
files — that colouring worked.

Fix (TUI crate only, `model.rs::fragment_spans`): the
verbatim prefix check is replaced by a whitespace-tolerant
alignment — a whitespace char in the description matches a
whole whitespace run in the source, every other char must
match exactly — and the walk records a source-char →
description-char map, so highlight spans are carried from
source coordinates into the displayed fragment's. This
succeeds exactly when the normalized-equality lookup found
the line, and fails (plain) exactly when it did not;
synthetic sections are plain as before, and rows that
coloured before produce identical spans. The unit test
that pinned the old stays-plain behaviour was inverted to
pin the alignment, and two Python regression tests cover
the aligned-trailing-comment and double-space-signature
shapes. Verified end-to-end by a new cell-level PTY smoke,
`pty_header_colour_smoke.py`, on `order_service.py`
itself: keyword, name, and trailing comment cells now
carry their theme colours on every class/def header,
methods included.

## Addendum — 2026-12-04: Syntect fallback highlighting (PowerShell / Julia / HCL / Markdown) as built

Decided by Jojo after a measured probe: adopt syntect,
trimmed, as the fallback engine for the languages with no
tree-sitter grammar. The probe's numbers (this VM): trimmed
syntect ≈ +1.4 MiB estimated growth on the 40 MiB binary —
the real build grew it by 874,312 B (42,147,064 →
43,021,376) — and a full pass over the 3,049-line pp.ps1
takes ~246 ms, 3–4× the tree-sitter engine per line.

**Grammars.** syntect's bundled set contains none of the
four missing languages, and upstream PowerShell ships only
a `.tmLanguage` syntect cannot read — so the grammars are
vendored pinned copies, recorded in
`tui/syntaxes/PROVENANCE.md`: PowerShell, Julia and
Terraform are bat's pins (bat v0.27.0) — PowerShell (bat's own
converted copy), Julia (JuliaEditorSupport/Julia-sublime @
3366b10), Terraform (alexlouden/Terraform.tmLanguage @
54d8350) — while Markdown and its HTML companion come
from the older syntect-bundled revision (next section). `build.rs` compiles them into a syntect dump at
build time; startup loads the blob (~10 ms) instead of
parsing YAML (~0.5 s), and a grammar that fails to parse
fails the build loudly. `.hcl` files use the Terraform
grammar (the viewer maps its `hcl` id to it; the dedicated
HCL grammar is an `extends:`-only stub syntect rejects, and
the Terraform grammar declares the `hcl` extension itself).

**Markdown shipped via the older grammar** (Jojo's
decision, after the stop below). The first attempt used
Markdown's closure at bat's pin (sublimehq/Packages @
759d6ee, 26 files): it parses, links and dumps cleanly
under syntect 5.3.0 — but the grammar reaches paragraphs,
and through them bold/links/code spans, inline HTML and
top-level fenced code blocks, only via Sublime's
`branch_point`/`branch`/`fail` mechanism (setext-heading
disambiguation in `main`). syntect 5.3.0's parser
implements no branching at all, so those constructs
scored zero scopes; shipping it would have silently
degraded Markdown to headings-and-lists-only colour, and
it was stopped on that verification. The vendored
grammar is instead the older, pre-branching revision
syntect's own bundled set is built from — sublimehq/
Packages at the pin syntect v5.3.0 records for its
bundled Packages submodule (`fa6b862`), recorded in
`tui/syntaxes/PROVENANCE.md`. Verified before wiring, with
the same driving code: headings scope
(`markup.heading.*`, title text in
`entity.name.section.*`), a paragraph's bold, link and
inline code all scope, and a fenced block scopes as raw
with its language name as a constant. The same
revision's HTML grammar is vendored alongside as a
companion — the Markdown grammar `include`s
`scope:text.html.basic` for inline HTML — and sits in
the set only so those includes resolve; it is never
selected as a viewer language. (Its own CSS/JS embeds
stay inert: those syntaxes are not in the set, and
fenced-code embeds for languages outside the set stay
unscoped inside the fence, which itself scopes as raw.)

**Engine and mapping** (`tui/src/fallback.rs`). A ParseState
+ ScopeStack walk produces the same `FileHighlights` shape
as the tree-sitter engine (per-line char spans); both the
parse state and the scope stack are carried across lines
(the operations are deltas — a line inside a block comment
emits no operations and is styled by the inherited stack).
Scopes map to the ten theme groups by prefix, in this
order: `keyword.operator.*` → Operator (before the keyword
root it shares), `variable.other.member.*` → Property
(before the variable root), `support.function.*` /
`entity.name.function.*` → Function, `entity.name.tag.*`
→ Tag, `storage.type.*` →
Type, `support.variable.*` → Variable, then the Markdown
assignments — `markup.heading.*` → Type (headings are
this tool's section titles in a Markdown file; the title
text inherits it from `entity.name.section.*` on the
outward walk), `markup.raw.*` → String (inline code and
fenced blocks are literals), `markup.underline.link.*` →
Property (link destinations; the description text stays
unstyled under its `meta.link.*` scopes),
`markup.quote.*` → Comment, `markup.bold.*` /
`markup.italic.*` → Keyword, and the list bullet scopes
(`markup.list.*` containing `.bullet.`) → Operator (the
wider `markup.list.*` scopes wrap the whole item's text
and stay unstyled, so list text keeps the default
colour) — then by root:
`keyword` → Keyword, `string` → String, `comment` →
Comment, `constant` → Constant, `variable` → Variable.
Unmapped scopes (`punctuation.*`, `meta.*`, …) stay
unstyled; the stack is walked outward until a scope maps,
so an interpolated variable inside a string still paints
as a variable. `theme.toml` therefore applies to fallback
languages exactly as to grammar languages, headers
included (pp.ps1's section titles colour now, through the
existing correspondence path).

**Where it runs.** Once per file open / reload / save
re-read, via `highlight::highlight_with_fallback`;
`highlight()` itself is unchanged and tree-sitter spans
are bit-for-bit what they were. **Edit mode uses the
Static span provider for fallback languages** (deliberate
v1 decision): the ~250 ms whole-file pass must not run per
edit pause, so `make_live` in `app.rs` never constructs a
live provider for them — buffers render the at-open spans
for the whole session, and a save's re-read refreshes them.
Create sessions in fallback languages behave the same
(plain buffer until the first save lands it as a real
file). The dependency is syntect =5.3.0 with default
features off (no bundled syntaxes/themes) on the
oniguruma engine; the engine switch is the `regex-onig`
feature on the two Cargo.toml lines — `regex-fancy`
(pure Rust) is the fallback if the onig C build is ever a
problem on Windows (untestable here).

**Validation.** New unit tests pin the mapping (incl.
operator-before-keyword, unmapped → default), the exact
engine selection (the four languages only; grammar
languages never engage), named PowerShell groups
on real lines (cmdlet → Function, `$null` → Constant,
comment → Comment, `if` → Keyword, string → String),
Julia/Terraform smoke spans, Markdown spans on the four
constructs that scored zero under bat's pin (heading →
Type, bold → Keyword, link URL → Property, inline code
and fence body → String, quote → Comment, bullet →
Operator), block-comment state carry,
and — at the app level — that a `.ps1` edit session and a
`.ps1` create session hold no live provider and keep
at-open spans across an edit. New PTY smoke
`pty_fallback_smoke.py`: cell-level fg on the
fixture's header and body, the real pp.ps1 coloured in
collapsed and expanded views, a Julia fixture coloured, a
Markdown fixture coloured (heading, bold, fence — flipped
from the plain-rendering assertions of the exclusion
build) plus a real repo Markdown file's heading cells,
and a byte-exact `.ps1` edit save with fg unchanged after
typing. Full tui suite green (193 lib + integration +
goldens byte-unchanged), main package 233/233, all
pre-existing PTY smokes at their established counts.
Note: the Step 0.5 colour smoke's standing expectation
"pp.ps1 renders with zero fg SGR" is superseded — that is
precisely the gap this addendum closes; no scripted smoke
still asserts it (the new smoke asserts the opposite on
the real file).

## Addendum — 2026-12-04: Chrome pass as built

A framed, themed chrome for the viewer, built in three
stages on `feature/tui-viewer`:

- **Stage 1** (`9aefbec`, `tui/src/theme.rs` + a small
  `app.rs` touch): highlight entries gain a `background`
  field (table form only; a bad background invalidates
  the whole entry), and the theme file gains a `[ui]`
  table — `border` / `accent` / `background` /
  `chrome_background` / `footer_hints` — parsed per entry
  over the defaults, listed by `--theme` under a `ui:`
  heading. A non-table `[ui]` falls back to the UI
  defaults alone and does not invalidate the highlight
  theme.
- **Stage 2** (`20e6ebb`, `tui/src/app.rs` only): the
  frame and footer. When the border is not `none`, a
  ratatui `Block` frames the view; the FileHeader row
  moves into the top border's title (middle-truncated),
  and the footer row — hint badges plus a right-aligned
  `line X / Y` position indicator — lives inside the
  frame as the inner area's last row.
- **Stage 3** (this addendum's commit): validation, the
  PTY harness updates, a new chrome smoke, these docs,
  and the framed screenshot. No code changes were needed
  — every Stage 2 PTY failure classified as a harness
  layout assumption, none as a defect.

**Defaults chosen.** Border `Rounded`, `footer_hints`
on, accent `LightBlue`, no background tints (both
backgrounds unset = terminal default). The border and
the footer hint badges are painted in the accent; badge
text is `Black` on the accent background.

**EDIT_HINT as hint state.** In edit mode the plain
`EDIT_HINT` status string is no longer treated as a
message: it is the hint *state*. With footer hints on it
renders as the edit-mode badges (save / discard / copy /
cut); with hints off it renders as the plain `EDIT_HINT`
line, exactly as before the pass, and still occupies a
row. Every other status string (including pending
prompts) is a message and takes the footer's left side,
with the position indicator right-aligned when it fits.

**Chrome-off equivalence rule.** `border = "none"` +
`footer_hints = false` + no backgrounds reproduces the
pre-pass rendering byte-for-byte — same rows, same
columns, footer only when a status exists. A unit test
pins this; the PTY chrome smoke also asserts it at the
screen level (no border glyphs, header as row 0, content
rows equal to the `--dump` rows).

**Scrolling.** Framed, the FileHeader row is not a
content row, so a single mapping — `first_rendered_index`
(scroll clamped to at least 1 when framed and unscrolled,
i.e. rendering starts at row 1; once scrolled it starts
at `scroll`) — is shared by draw, the terminal cursor,
and both mouse paths, so they cannot drift. Content
origin is (+1 col, +1 row) inside the border, and the
edit soft-wrap width shrinks by the two border columns.

**max_scroll off-by-one (disclosed by Stage 2).** The
pre-pass `max_scroll` subtracted the raw area height and
a hand-tracked status height; Stage 2 rewrote it over
`content_height()` (area minus border rows minus the
footer row when one renders). The old formula could
allow scrolling one row past the last content row in
some footer states; the new one is exact by
construction, and chrome-off keeps the legacy
row accounting everywhere else.

**Interpretation calls.**

- The position indicator's `X` is the selected row's
  *displayed* source line (the number in its gutter,
  live-shifted below an edit buffer), `Y` the total
  displayed line count (also live-shifted; in a create
  session, the buffer's line count).
- A status message and the indicator share the footer:
  the indicator is dropped, not wrapped, when both do
  not fit the width.
- At narrow widths the badge row clips like any other
  footer content (the 40-column PTY smokes see the first
  badges only); no badge is ever dropped selectively.
- Stage 3 harness updates kept every suite's check
  count: absolute cell coordinates shifted by the
  frame's (+1, +1) origin, `EDIT_HINT`-text expectations
  became edit-badge expectations where the hint is now
  badges, and status checks match the status inside the
  frame rather than at column 0. The wrap smoke's token
  now wraps at 32 columns of text width (was 34), and
  its badge check reads the `Esc discard` badge, the
  distinguishing edit badge that fits a 40-column footer.
- The comments smoke's `/tmp` fixture was reconstructed
  (again) from the script's assertions, this time with
  the struct's doc comment landing the section's start
  line on line 5 as the gutter check expects.

**Validation.** TUI suite 242 green, main package
233/233, goldens byte-unchanged. All 15 pre-existing PTY
smokes at their established counts, plus the new
`pty_chrome_smoke.py` at 15 checks (frame + title,
footer badges + position, indicator tracking, chrome-off
equivalence, accent recolour at the cell level,
background painting of padded cells). Screenshot:
`rrg-tui-screenshots/chrome-pass.png` (110×36, default
theme, `order_service.py`), pixel-verified with PIL —
all 199 border-glyph cells carry the accent fg in the
pyte grid and the PNG holds 10,561 pixels of exactly the
accent colour as the renderer maps it (ANSI bright blue,
RGB 92,92,255), badges included.

## Addendum — 2026-12-04: Theme switcher as built

Jojo's ask, in his words: presets you can switch, the
look updates in real time, plus a custom one. `--theme`
as a static listing was not the feature — this is.
Three stages, three commits.

**Stage 1 — presets + switching.** `theme.rs` gains
`PresetId` (Default / Midnight / Contrast / Bare /
Custom) and `ThemeSet`, the holder the app keeps: the
four built-in themes plus the Custom slot (the startup
file resolution) and the active preset. A preset is a
complete look — highlight styles and `[ui]` chrome as
one `Theme` value. Values chosen:

- **Default** — exactly `Theme::built_in()`; a file-less
  run renders byte-identically to before.
- **Midnight** — accent and function `#7aa2f7`, content
  background `#0f111a`, chrome background `#171a2b`;
  keyword light-magenta, string light-green, comment
  gray + italic (dark-gray would sink into the ink),
  type light-yellow, constant light-cyan, property
  light-blue, tag light-red.
- **Contrast** — the vivid light variant of every named
  colour, keyword light-magenta + bold, property /
  variable / operator white, comment gray + italic;
  accent yellow, no tints.
- **Bare** — built-in highlights with border `none` and
  footer hints off: the pre-chrome shape.
- **Custom** — the theme file's resolution, unchanged
  semantics.

Startup activates Custom when a theme file was there
(valid or not — the invalid badge behaves exactly as
before), Default otherwise. View-mode `t` cycles
Default → Midnight → Contrast → Bare → Custom,
skipping Custom when no file is available; the swap is
in place (theme, invalid flag and header badge move
together via `sync_theme_from_set`) and the status line
names the preset (`theme: Midnight`) through the
ordinary status mechanism. In edit mode `t` types the
letter — pinned by test. The view footer gains a
`t theme` badge. `--theme` appends a `presets:` section
(active marked; Custom's source as path / `(invalid)` /
absent); the listing above it is byte-stable.

**Badge separator removal (interpretation call).** With
six badges, the footer's badge row plus the position
indicator no longer fit an 80-column framed footer
(68 + 1 + 10 > 78 content cells), and the indicator —
which by the established rule yields only when it
cannot fit — stopped appearing at the commonest width.
Rather than drop a badge or the indicator, the badges
lost their separator spans: each badge carries its own
padding, so neighbours still sit two spaces apart, and
at 80 columns everything fits again (63 + 1 + 10 ≤
78). Every pinned expectation — the framed-draw unit
test and the chrome smoke's badge and indicator checks
— passes unchanged.

**Stage 2 — live reload of Custom.** The event loop's
poll is unified: it blocks for `Model::poll_wait()`,
the sooner of the re-highlight debounce deadline and a
500 ms theme tick (previously it blocked indefinitely
when no re-highlight was pending). Each timeout stats
the theme file once — signature `(mtime, len)`, the
length riding along so a same-tick rewrite registers on
coarse-mtime filesystems — and re-resolves it into the
Custom slot on change. No threads, no watcher crates.
Rules, all pinned by tests:

- On Custom, a valid edit applies at once; on a
  built-in preset the slot updates silently, so cycling
  to Custom lands on the fresh file.
- An invalid edit keeps the last good theme and raises
  the badge. **Badge call:** the existing string
  `[theme: invalid, using defaults]` is kept unchanged
  (it is pinned by the startup unit test; no PTY smoke
  pins it). In the live case the wording is slightly
  off — what is kept is the last good look, not the
  defaults — and that trade is recorded here rather
  than by inventing a second badge string.
- Deleting the file keeps the last good look, clears
  the badge, and Custom stays in the cycle (it was
  there). A file appearing where none existed joins
  the cycle from then on, silently.

**Stage 3 — validation.** TUI suite 261 green (244 lib
+ 6 bin + 2 golden + 9 highlight; 19 new tests across
the stages), main package 233/233, goldens
byte-unchanged. All 16 pre-existing PTY smokes at their
established counts with **no harness changes** — the
event-loop change did not disturb the edit-live
debounce timing — plus the new
`pty_theme_switcher_smoke.py` at 18 checks (the cycle
at cell level incl. Midnight's tint and accent, Custom
startup, live recolour, invalid-edit badge + last-good
retention, recovery). Screenshot:
`rrg-tui-screenshots/midnight.png` (110×36, Midnight on
`order_service.py`, one `t` from Default), rendered by
`capture_midnight.py` honouring fg and bg, and
pixel-verified with PIL: all 199 border-glyph cells
carry the accent in the pyte grid; the PNG holds
687,918 pixels of exactly the ink `#0f111a`, 63,664 of
the panel `#171a2b`, and 1,320 of the accent `#7aa2f7`.

## Addendum — 2026-12-04: Defect fix — the `c` (compact) toggle now reports itself

**What was reported.** On Windows, the `c` key appeared
dead in cmd.exe and in Git Bash under winpty, while the
same key visibly worked in PowerShell / Windows Terminal.
The files used in the failing shells were INTEGRATION.md
and code files; the working test was theme.toml.

**What the mechanism actually was.** Not an input bug.
The event loop already discards `KeyEventKind::Release`
events, so the press+release double-toggle theory was
checked against the code and disproven — the filter
exists. The real cause: `toggle_compact` was the only
toggle that set no status message (`cycle_theme` sets
`theme: <name>`; the compact toggle set nothing). Its
sole visible effect is root line rows appearing or
disappearing, so on a file with no root gap lines the
keypress changed nothing on screen — indistinguishable
from a dead key. theme.toml has blank lines between its
tables, which are root rows, so the same key visibly
worked there. Same binary, different file, opposite
impression.

**The change.** `toggle_compact` now sets the status to
`compact: on` / `compact: off` through the ordinary
status mechanism, mirroring the theme key's pattern —
transient, replaced by the next real status message.
Nothing else changed: the toggle itself, the anchor
relocation, and the footer rendering are as before.

**Validation.** Unit: the existing toggle test now pins
the status in both directions, and a new test pins the
reported case — a file with no root lines, where the
rows do not change and the status is the toggle's only
effect. TUI suite 262 green (245 lib + 6 bin + 2 golden
+ 9 highlight), goldens byte-unchanged, main package
233/233 untouched. PTY: the truthful/compact smoke was
extended from 14 to 19 checks — the status text is now
asserted on toggle in both directions, and a second
session opens a no-root-lines file and asserts
`compact: on` appears there; all 16 other suites pass at
their established counts.

## Addendum — 2026-12-05: The viewer is renamed `gev`

The binary and crate formerly named `rrg-view` (the working name used
throughout the historical text above) are now **`gev`** — Jojo's
backronym: **G**lance, **E**dit, **V**iew. The rename is total: package,
`[[bin]]` and `[lib]` names, user-visible strings, and doc comments.
The `rrg` CLI and library are unchanged and keep their name; the theme
file stays at `~/.config/rrg/theme.toml`.

## Addendum — 2026-12-05: `--help` arrives, `--theme` retires

Two CLI-surface changes at Jojo's direction. `gev --help`
(or `-h`), as the sole argument, now prints a real help
page — usage, the view/edit key bindings, the config
files, and the supported-language lists — to stdout and
exits 0; a usage error appends a `try gev --help` hint
to the terse usage on stderr. The language lists are
built by classifying a candidate id list against the
live registries (grammar table × highlight queries,
embedded profiles, the syntect fallback set), with tests
pinning the classification, so the page cannot drift
from the behaviour it describes.

`--theme` is removed: the presets announce themselves
on the `t` key, the choice persists in `state.toml`,
and the auto-created theme template documents itself,
so the static listing no longer earns its place.
Passing `--theme` — like any unrecognised `--` flag —
is now a usage error (exit 2); the listing machinery
(`format_listing`, `format_presets_section`) is gone,
and THEME.md is rewritten around the badge/startup
behaviour instead. The historical addenda above still
describe `--theme` as it was when they were written.
