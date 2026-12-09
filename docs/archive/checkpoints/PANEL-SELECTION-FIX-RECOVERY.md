# Panel-selection fix — recovery record

Status: **COMPLETE + STAGED** on `wip/panel-selection-fix` and
`windows-w5-verify`, awaiting Jojo's review and Windows verification.
Baseline: `4080bf2` (MD Enter fix). A8i not begun — this checkpoint is
its prerequisite, per Jojo's direction (2026-12-09): fix the two
selection defects first.

## Jojo's report (Windows, live)

1. **The selection does not update after the AI panel is open.** A
   selection made before opening the panel is honoured
   (ask-on-selection works), but changing the mouse selection in the
   outline while the panel is already open has no effect — the panel
   keeps targeting whatever was selected when it opened.
2. **Clicking a section title does not show a selection.** Clicking a
   section title row gives no visual indication that anything is
   selected, and does not register as a selection the way a body-text
   drag does.

## Root causes (one sentence each)

1. The outline `TextSelection` state *does* update while the panel is
   open (the gesture layer in `app.rs`/`mouse.rs` runs before the
   panel's mouse block), but `ai.target` was snapshotted exactly once
   in `open_ai_panel` and nothing ever re-read `selection_target()`
   afterwards — the preview (`ai_preview`) and the send
   (`ai_pending_messages`) both consume the frozen target, so the new
   selection painted on screen and went nowhere.
2. A selection existed only as a drag-created `TextSelection` (a press
   becomes one only past the two-cell drag threshold in
   `textsel::drag_crossed`); a plain click on a section header only
   moved the cursor on the press and performed the deferred fold
   toggle on the release, so `selection_target()` returned `None` for
   it, ask-on-selection fell back to the cursor-section target, and
   nothing painted.

## The fix

### Defect 1 — the target follows the selection (`ai_follow_selection`)

New `Model::ai_follow_selection` (`tui/src/app/ai_panel.rs`), called
**only from the outline mouse gestures** in `tui/src/app/mouse.rs` —
drag growth and drag finalisation in `press_drag`/`press_end`, and
the release that settles any outline click in `press_end`. Semantics:

- Panel open, not streaming, session history empty → the target is
  re-read from the live selection: a changed selection retargets the
  panel; a gesture that cleared the selection (a plain click) drops a
  *selection* target back to the cursor's section/gap target
  (`ai_target()`); a cursor target is left alone.
- **In-flight turns never retarget**: the follow is a no-op while
  streaming, and a dispatched turn puts its question in the history
  at dispatch, so the history-empty guard independently freezes the
  target from the moment of the send. Once a conversation has
  started it owns its target — a different selection restarts it at
  the next open, exactly as the pre-existing reopen rule behaved.
- **Panel-side gestures never follow**: clicks and drags inside the
  panel, wheel scrolls, and typing do not call the follow and leave
  the target untouched — the same discipline the open-time snapshot
  had. (`ai_send` deliberately does *not* re-follow: the pinned
  behaviour "the snapshot survives a programmatic `clear_selection`"
  stands; the mouse gestures are the only user paths that change the
  selection while the panel is open, and they all follow.)
- The send-preview discipline is preserved by construction: the
  preview line and the pending messages both read `ai.target`, so
  the target shown is the target sent.

### Defect 2 — a title click selects the section

A section header row has two click zones, split where the row's own
rendering splits them (`model::header_text`:
`{number:>width} {marker} | {title…}`):

- **The gutter** — columns `0..=width + 3` (line number, fold marker,
  `|`): the fold control. A click there keeps the click's original
  action, the fold toggle (panel closed, double-click suppression as
  before). The marker is the fold glyph; its zone is the button.
- **The title text** — everything past the gutter: the section's
  name. A click-without-drag there **selects the section**: it sets
  the new `Model::selection_section: Option<Path>`, does not toggle,
  and works with the panel open or closed. A click on a body row is
  unchanged (cursor placement only); a drag anywhere is unchanged
  (rendered-text selection, superseding any click).

`selection_section` is a selection in its own right, row-addressed
rather than cell-addressed:

- `selection_target()` reads it when no text selection is active and
  contributes the section's **full range** through the same target
  construction a drag selection uses — so the target is identical to
  dragging over the section's folded header, and every consumer (the
  panel open, the follow, the send, the future A8i) reads it through
  the one path with no special case. Because it names the section
  rather than screen cells, the target is the full range even when
  the section's rendered span is taller than the viewport.
- The draw paints it with the existing machinery: `render.rs`
  synthesises a `TextSelection` over the section's visible span
  (header row through its last belonging row —
  `section_text_selection` in `mouse.rs`) and runs the same
  text extraction and REVERSED paint a drag selection gets, so the
  highlight and the Ctrl+C copy cannot drift apart. A span taller
  than the viewport paints its visible part.
- Lifecycle is the text selection's: `clear_selection` clears both,
  and the key interception treats it as an outline selection (Esc
  clears it, Ctrl+C copies it, `a` asks on it, and while the panel
  is open panel keys leave it alone as the sent marker).

## Tests (+8, all in `tui/src/app/tests.rs`, all platform-independent)

- `panel_target_follows_a_new_selection_made_while_open` — drag a new
  selection with the panel open: target, preview and the sent first
  message all carry the new selection.
- `panel_target_falls_back_when_an_outline_click_clears_the_selection`
  — a plain click on a root row clears the selection; the target
  falls back to the cursor's gap block.
- `panel_target_stays_with_the_conversation_after_the_first_send` —
  after the first send, a new selection changes neither the target
  nor the follow-up preview.
- `panel_target_never_retargets_an_in_flight_send` — against the
  drip stub: a drag mid-stream leaves the dispatched target intact.
- `title_click_selects_the_section_and_the_gutter_still_toggles` —
  title-text click: no toggle, no text selection, target equal to
  the folded-header drag target (blocks, container, path), copy text
  extracted, Esc clears; gutter click still toggles and selects
  nothing.
- `title_click_on_an_expanded_section_paints_its_whole_span` —
  REVERSED asserted on the section's body rows (not the cursor row),
  and its absence on the rows outside the section.
- `title_click_then_a_opens_the_panel_on_the_whole_section`.
- `title_click_retargets_an_open_panel_and_the_send_follows` —
  preview and sent message both carry the clicked section.

No existing test or pin was modified. The two pre-existing click
pins (`view_click_toggles_on_release_and_a_drag_selects_instead`,
clicking the `|` column, and
`framed_mouse_click_toggles_the_section_under_the_inset…`, clicking
the gutter) pass unchanged — both click inside the gutter zone.

## Counts and footprints

- Grand total **1286 Linux** (baseline 1278, +8): rrg **259**,
  gev-ai **307**, gev-editor **575** (567 + 8), gev-cli **145**.
  Expected Windows **1280** (1272 + 8; no platform-gated code).
- gev-editor release (Linux): 53,665,344 → **53,667,360 B** (+2,016 B).
  gev and rrg untouched.
- PTY smoke: **67/67** against the rebuilt binary. No new smoke
  scenarios: the behaviours are pinned in-process through the real
  event dispatch (`handle_mouse`/`handle_key`) and TestBackend
  draws, the same evidence style the Undo checkpoint used; harness
  scenarios are recorded as deferred, not silently skipped.
- Goldens unchanged. No new dependencies.

## Jojo's manual checks (Windows)

Pull + rebuild first, then:

1. Open a file, press `a` to open the panel, then — with the panel
   still open — drag a *different* selection in the outline: the
   preview line above the panel input retargets to the new
   selection's lines, and Enter sends about the new selection.
2. With the panel open and a selection target showing, plain-click a
   body/root row: the preview falls back to the cursor's section.
3. Click a section title's **text**: the section's span highlights
   (header and body rows), nothing folds or unfolds, and pressing
   `a` (or clicking the title with the panel already open) targets
   the whole section. Click the fold marker / gutter of a title:
   it still folds and unfolds, and selects nothing.
