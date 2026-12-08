# A8i.1 — recovery record

Status: **COMPLETE + STAGED** on `wip/a8i1-checkpoint` and
`windows-w5-verify`, awaiting Jojo's review and Windows manual
verification. Baseline: `cd68a85` (panel-selection fix). Governing
spec: `~/workspace/rrg-a8i-plan.md` **as amended** (Amendment 1: the
undo checkpoint `b3470f2` is the base; Amendment 2: the modeless
design — Jojo approved the plan as amended 2026-12-09, decisions
2–6 as recommended, A8i.1b included). This record covers **A8i.1
only** — the vertical slice. A8i.1b (blank-file generation) and
A8i.2 (edges and refusals) are NOT begun.

## What was built

The modeless selection-edit flow, end to end, in `tui/` only.
gev-ai's public surface is untouched; no new dependencies; no
config, state, or log format changes.

1. **Protocol note** (`EDIT_PROTOCOL_NOTE`, `ai_panel.rs`): when a
   conversation's target is a selection, the first user message —
   under every context policy, inside the token estimate — gains
   a short host-side note: *if asked to rewrite the selected
   lines, reply with the complete replacement for the whole
   selection as exactly one fenced code block and nothing else.*
   The system message is byte-identical to an ask's (pinned at
   the wire level against the recording stub). Plain asks carry
   no note (pinned).
2. **Send-time range-shape check** (`ai_edit_shape_check`, called
   from `ai_send` after the A8d freshness gate and the target
   recapture): a selection send proceeds exactly when its
   snapshot is ONE contiguous block inside ONE section's edit
   range (the section plus its trailing blank gap, measured
   against the edit home — see below). Multi-block,
   cross-section / gap / header-only (no container), and
   outside-the-edit-range shapes refuse **by name, before any
   network request** (request-count-zero pinned against the
   recording stub). Non-selection targets are untouched.
3. **Strict extraction** (`extract_proposal`): on a turn's
   `Final` reply against a selection target — think blocks
   stripped first (the editor's own copy of the CLI `-c`
   cleaner's rule, the deliberate small duplication the plan
   records), then the reply is a proposal exactly when what
   remains is ONE complete fenced block with nothing but
   whitespace outside it and non-whitespace content inside
   (the empty rule). Prose, prose-around-a-block, two blocks,
   and unclosed fences extract to nothing: the reply stays an
   ordinary answer, no offer, no failure notice (Amendment 2:
   *it was just an answer*). The NEED loop is reused unchanged —
   a NEED-then-block turn offers the draft after the fetch
   round (pinned).
4. **Proposal state** (`AiProposal` on the panel): the target
   snapshot, the containing section's path, and the extracted
   lines, held between the turn's completion and its
   consumption. Announced once as a transcript notice and
   carried by the preview line (`draft ready — Enter to review
   it in the editor · Esc discards the proposal`). A new send
   supersedes it (cleared at dispatch), closing the panel
   discards it, a conversation reset discards it.
5. **Apply-as-draft — the apply key is Enter** on an empty
   input while a proposal is pending (the plan §5.1's named
   candidate). It takes precedence over Enter's
   thinking-block toggle (the toggle remains on the thinking
   header's click); with text in the input, Enter sends as
   always.
6. **The landing** (`ai_apply_draft`): re-validates, then
   builds the draft through the existing machinery —
   - the **snapshot-equality check** (plan §5.3 layer 2): the
     snapshot's block source is compared against the live
     lines; a mismatch refuses and drafts nothing (pinned at
     the seam by mutating the model's lines, since the modal
     panel makes it unreachable interactively);
   - the **identical-proposal short-circuit**: a proposal
     equal to the selected lines names itself
     (`the proposal matches the selected lines — nothing to
     draft`) and opens no session;
   - the buffer is built by the existing `make_edit_state`
     on the edit home (now `pub(super)`, shared with edit
     entry — one buffer construction for hand edits and AI
     drafts), and the proposal is spliced in by the one new
     engine operation (below). The session is installed
     exactly as edit entry installs it (live provider, fresh
     edit-scope search), the panel closes, and the status
     reads `AI draft — review · Ctrl+S keeps it · Esc
     discards`. From there everything is the ordinary
     editor: edit the draft freely, Ctrl+S (hash guard,
     Policy B reconstruction), Esc-discard, and — via the
     undo checkpoint — Ctrl+Z, including after a save
     (pinned: save an A8i draft, Ctrl+Z, the guarded write
     restores the file's original bytes exactly).
7. **The one new engine operation**
   (`EditState::replace_lines`, `tui/src/edit.rs`): replaces
   buffer lines `start_idx..=end_idx` with the proposal's
   lines as ONE undo unit. Policy B endings pinned: inserted
   lines take the ending a line created at that point would
   take (dominant, else the line above, else LF), **except
   the last inserted line, which inherits the last replaced
   line's ending exactly** — including `None`, so a file
   without a final newline stays without one, byte-exactly
   (pinned at engine level and end-to-end). Sets dirty,
   bumps version once, cursor at the first replaced line.
8. **Edit home resolution** (`ai_edit_home`): a display node
   compresses a wrapper chain into one row keyed by its head,
   so when the selection's container is a chain's rendered
   target, the draft is built over the **chain head's**
   section — the same resolution as the MD Enter fix — and
   the shape check measures the block against the home's
   edit range. A container no display node renders (an
   intermediate chain link) is its own home.

## Readings and divergences, flagged

- **Comments view is NOT refused at send.** The A8i.1 brief
  listed comments-view selections in the send-time refusal
  set, but the PTY smoke pins the opposite behaviour
  (scenario 27: a comments-view selection *ask* goes out and
  targets the comment lines), the plan's §2.5 states
  selection-ask works there, and the 67/67 PTY bar is an
  A8i.1 bar in both the plan and the brief. The first PTY run
  of this checkpoint was 66/67 with exactly that check
  failing. Resolution, per the plan-governs rule: comments-
  view selection sends proceed as asks (protocol note and
  extraction included), and the edit refusal lives at the
  **landing**, where applying a draft in comments view
  refuses with edit entry's own wording (`editing isn't
  available in comments view yet — the proposal was
  discarded`). §6's send-time row for comments view was
  written against the armed-mode design, where an edit send
  was a distinct thing; modeless, the landing is the first
  moment an edit is actually attempted. Pinned in-process
  (`a8i_comments_view_selection_asks_but_a_draft_cannot_land_there`).
- **Extraction failure is silent.** §3.5's failure notices
  (`no clean code block — nothing drafted`) were written for
  the armed Edit mode, where every send was an edit send.
  Amendment 2 governs the modeless shape: a non-extracting
  reply *was just an answer* — no offer and no failure
  notice. The named statuses live where a draft is actually
  at stake: the offer, the identical short-circuit, and the
  landing refusals.
- **Plain text is not section-less.** §2.5 expected fallback
  files to have no sections; measured against this build,
  the generic tier synthesises ONE whole-file `text` section
  for plain text (verified in the outline JSON), so a
  plain-text selection has a container and an edit range and
  is editable like any section. The genuinely section-less
  outline is a blank-lines-only file; its selections refuse
  by the no-container branch (pinned).
- **The landing's only gate is `make_edit_state`** (no file
  backing), per §6's row: a file read-only *on disk* opens
  its draft and fails at Ctrl+S through the existing save
  path's error status. (Hand entry additionally probes
  writability at entry; the landing deliberately follows
  §6 rather than the probe.)

## Tests

23 new, all in gev-editor, all platform-independent:

- **Engine** (`edit.rs`, 5): `replace_lines` splice +
  final-ending inheritance; buffer-end `None` preservation;
  no-dominant ending derivation (line above, then the
  inserted line); one-undo-unit (undo restores the clean
  pre-replace buffer, redo replays); no-op shapes record
  nothing.
- **App** (`app/tests.rs`, 18): request shape (note present
  on a selection send, system message byte-identical, note
  absent on a plain ask — wire-level via the recording
  stub); the offer + landing splice (buffer contents, dirty,
  AI-draft status, file untouched before save); save writes
  the hand-computed whole file; **save-then-Ctrl+Z restores
  the original bytes** (`undone — saved`); Esc-discard
  leaves the file byte-identical; extraction matrix (prose /
  two blocks / prose-around-a-block / empty block offer
  nothing; think-block-then-fence extracts; NEED-then-block
  offers); identical-proposal short-circuit;
  snapshot-mismatch refusal at the seam; a new send
  supersedes a pending proposal; the title-click flow
  (Jojo's manual-gate shape) lands on the clicked section;
  the refusal set with request-count-zero (multi-block,
  cross-section, section-less, outside-edit-range by a
  hand-built target); comments view asks but cannot land;
  CRLF draft keeps Policy B endings end-to-end; a file
  without a final newline gains none.

## Counts (Linux, decomposed; all suites green)

| Package | Lib/bin unit | Integration | Total | Δ vs `cd68a85` |
|---|---:|---:|---:|---:|
| rrg (root) | 195 | 64 | 259 | — |
| gev-editor (tui) | 580 | 18 | **598** | **+23** |
| gev-ai (ai) | 285 | 22 | 307 | — |
| gev-cli (cli) | 88 | 57 | 145 | — |
| **Grand total** | | | **1309** | **+23** |

Expected Windows grand total **1303** (1280 + 23; every new
test is platform-independent — loopback stubs, temp files,
byte assertions; no platform-gated code was added).

**Goldens: unchanged** — no golden file is in the diff, and
the golden suite passes (2/2). The feature is invisible until
invoked.

**PTY smoke: 67/67** against the rebuilt release gev-editor
(after the comments-view correction above; the first run was
66/67 on exactly that scenario).

## Footprints (release, this machine)

Method as at A8g: `cargo build --release` per package into
the shared target dir; closures by `cargo tree --prefix none
--edges normal`, unique name+version lines, self excluded.

| Binary | Package | Size (bytes) | External closure |
|---|---|---:|---:|
| `gev` | gev-cli | 9,420,728 | 177 |
| `gev-editor` | gev (tui) | **53,697,160** | 315 |
| `rrg` | rrg (root) | 44,583,168 | 81 |
| — (library) | gev-ai | — | 158 |

gev-editor delta vs `cd68a85` (53,667,360 B): **+29,800 B**,
all A8i.1 (panel state, note, extraction, landing, one engine
operation). Closures unchanged everywhere — no manifest or
lockfile edits in the diff (4 source files: `tui/src/edit.rs`,
`tui/src/app/ai_panel.rs`, `tui/src/app/edit_session.rs`,
`tui/src/app/tests.rs`).

## Jojo's manual gate (Windows)

Pull, rebuild, then one real edit each way:

1. **Save once.** Open a Rust file, click a function's
   **title text** (the whole section selects), press `a`,
   type `Rewrite this function.` (or select body lines by
   drag and ask for a rewrite of them), wait for
   `draft ready`, press **Enter** — the panel closes into
   the draft with the `AI draft — review · Ctrl+S keeps it ·
   Esc discards` status. Review it, **Ctrl+S**: the file
   changes only inside the section. Then **Ctrl+Z** steps
   back over the save (`undone — saved`).
2. **Discard once.** Repeat the ask, land the draft, press
   **Esc** and confirm: the file is byte-identical to
   before the ask.
3. Spot-checks if convenient: a plain question about a
   selection (`Explain these lines.`) answers in the panel
   with no draft offered; selecting lines across two
   functions and pressing Enter to send refuses by name
   and sends nothing.

## Not in this checkpoint

A8i.1b (blank-file generation) and A8i.2 (the §6 edge table:
the freshness re-pin at the edit entry point, the
hash-guard-through-draft pin, the folded-header preview
wording, refusal polish) are untouched and unbegun, per the
checkpoint discipline. The keyboard line-selection gap
(plan §2.4) remains a separate viewer question.
