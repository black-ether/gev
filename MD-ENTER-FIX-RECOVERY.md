# MD-ENTER-FIX — Enter on a chain-head row landed on the chain target's line

Status: **COMPLETE + STAGED** on `windows-w5-verify` and
`wip/md-enter-fix`, awaiting Jojo's review. Baseline:
`b3470f2` (Undo checkpoint staged).

Report (Jojo, Windows, live, 2026-12-09): `gev open
README.md`; source line 46 is `- **Glance** — the folded
outline,…`. Pressing Enter on that line's row entered the
editor at line **47**, not 46. Pressing Enter on the row
above it landed at 45.

## What line 46 actually is

Not a heading, and not a plain body line. The Markdown
producer splits the bullet paragraph into a `text`
section spanning 46..=47 whose only child is a `text`
section at 47..=47 (the indented continuation line). A
`text` section with exactly one child is a **wrapper
link** (`Section::is_wrapper_link`, `src/model.rs:211`),
so the viewer's display tree compresses the chain into
ONE row: `Node { head = text(46..=47), target =
text(47..=47) }` (`tui/src/model.rs` `build_tree` /
`resolve`). By the display contract the row is numbered
by the **head's** start line — it displays `46` and
describes both fragments (`- **Glance** … › with syntax
colour throughout.`). Every other consumer agrees with
the head: the gutter number (`header_text_at`,
`tui/src/model.rs`), the row's body lines
(`body_lines` — computed over the head's range), and
`selected_line()` (`tui/src/app.rs:879`, head's
`start_line`).

## Root cause

The edit-entry path was the one dissenting consumer.
`enter_edit` (`tui/src/app/edit_session.rs`) resolved
the section at **`node.target`** — the chain's end —
and built the buffer over the target's range. For the
README row: buffer = lines 47..=47, cursor at 47. The
displayed line 46 was not merely missed by one — it was
**not in the buffer at all**, so the line Jojo clicked
could not be edited from that row. The save-and-stay
re-entry in `save_edit` resolved the target the same
way, keeping the two consistent with each other and
both inconsistent with the display.

The defect is general, not Markdown-specific: any
wrapper-link chain whose head and target start on
different lines mislands (tier-1 synthetic wrappers in
code files included — see the Python control test). A
body row owned by a chain head whose line precedes the
target's start would additionally have underflowed
`entry_line - target.start_line` (usize; `EditState::new`
does not clamp the cursor) — no such row exists in the
README tree (the head's only pre-target line is its
declaration line), but the fix removes the class.

Jojo's second observation resolves against the rendered
rows: the row above the `46` row is the heading's blank
body row for line 45, and Enter there landed at 45 —
which **agrees** with its displayed number, before and
after. The broken mapping was the chain-head row alone.

## Row mapping, before → after

Fixture = README lines 40–51 renumbered 1–10 (so README
46 = fixture 7), all sections expanded. "Landing" =
buffer `start_line + cursor_line`.

| Row (displayed) | Kind | Before | After |
|---|---|---|---|
| 1 `## gev — …` | Section (heading) | 1, range (1,10) | 1, range (1,10) |
| 1 (heading text) | Body | 1 | 1 |
| 2 (blank) | Body | 2 | 2 |
| 3 (paragraph) | Section | 3, range (3,6) | 3, range (3,6) |
| 4, 5 | Body | 4, 5 | 4, 5 |
| 6 (blank) | Body | 6 | 6 |
| **7 `- **Glance** …`** | **Section (chain head)** | **8, range (8,8)** | **7, range (7,8)** |
| 8 (continuation) | Body (owner = chain head) | 8, range (8,8) | 8, range (7,8) |
| 9 `- **Edit** …` | Section (chain head) | 10, range (10,10) | 9, range (9,10) |
| 10 (continuation) | Body | 10, range (10,10) | 10, range (9,10) |

## Fix

At the shared seam — both resolution sites in
`tui/src/app/edit_session.rs`, no producer or Markdown
special-casing:

- `enter_edit`: the section is resolved at the node's
  **head path** (`path` already carries it) instead of
  `node.target`. The chain target remains a display
  concept (header description fragments, header
  comment); it is no longer the edit target.
- `save_edit`'s save-and-stay re-entry: same change —
  the fresh buffer is built over the head section at
  the edited path, so entry and re-entry stay in
  agreement.

Consequences, all intended: Enter on a chain-head row
now opens the head's whole range (the buffer contains
the displayed title line and everything under it up to
the head's end + trailing gap, per `edit_range`);
body rows owned by a chain head land in that same
buffer, on their own line; a saved chain-head edit
splices over the head's range, which is the range the
buffer actually showed.

## Tests

Three new pins, all in `tui/src/app/tests.rs`, all
platform-independent; **no existing test or pin was
modified**:

- `enter_on_markdown_chain_head_row_lands_on_the_displayed_line`
  — the README-shaped fixture: the `46` row's landing,
  buffer contents (both chain lines present), the
  continuation body row, and both neighbours.
- `enter_lands_on_the_displayed_line_for_every_markdown_row`
  — the whole-table invariant: for every enterable row
  of the expanded fixture (Section / Body / RootLine),
  Enter's landing equals the number parsed from the
  row's own rendered text.
- `enter_on_python_wrapper_chain_row_lands_on_the_displayed_line`
  — the code-file control: a tier-1 synthetic `if`
  wrapper (head 1..=3) chained to the `def` inside it
  (target 2..=3) mislanded the same way; pins the
  landing, the head range, and save-and-stay re-entry
  over the head range after a shape-preserving edit.

Counts (Linux): rrg **259**, gev-editor **567**
(564 + 3 new), gev-ai **307**, gev-cli **145** —
grand total **1278** (baseline 1275). Expected Windows
**1272** (1269 + 3; the new tests are
platform-independent). PTY smoke **67/67** against the
rebuilt release binary. Goldens untouched.

## Jojo's manual check

Pull, rebuild, `gev open README.md`, expand the
`## gev — Glance, Edit, View` section: Enter on the
`- **Glance** …` row (46) now opens the editor with the
cursor on line 46 and both bullet lines in the buffer;
Enter on the continuation row (47) lands on 47 in the
same buffer.
