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

**Follow-up (2026-12-09): the offer fix** — Jojo's first live
use produced no apply-as-draft offer on either target kind;
the diagnosis and the relaxed extraction rule are recorded in
the follow-up section at the end of this document (plan
Amendment 3). The follow-up is staged on `wip/a8i1-offer-fix`
and `windows-w5-verify`, awaiting Jojo's retest.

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

## Follow-up (2026-12-09): the offer fix

Jojo's live report (Windows, the A8i.1 build): with a
function targeted by **title click**, he asked "add a short
comment at top this function". The model replied with a
thinking segment (rendered as `▸ thinking` in the panel)
and a single fenced rust block holding the whole function
with the comment added — and **no apply-as-draft offer
appeared**; it stayed a chat answer. The **drag selection**
approach failed the same way. His summary: "it can't
distinguish between chat vs modification request."

### Diagnosis — reproduced in-process, per reply shape

Each shape was driven end-to-end (recording stub +
scripted panel flow) for BOTH target kinds — title-click
section selection and drag selection — against the
`41a396d` build, before any fix:

| # | Reply shape | Target | Offer at `41a396d` | Where it died |
|---|---|---|---|---|
| a | `<think>…</think>` in the content + exactly one complete fenced block, nothing else | drag | **yes** | — (already pinned) |
| a | same | title click | **yes** | — |
| b | short prose line + one complete fenced block | drag | **no** | `extract_proposal`: `prose_outside` |
| b | one block + trailing prose remark | drag | **no** | `extract_proposal`: `prose_outside` |
| b | prose lead-in + one block | title click | **no** | `extract_proposal`: `prose_outside` |
| c | reasoning in the provider's `reasoning` delta field + block-only content | drag | **yes** | — |
| c | same | title click | **yes** | — |
| c | reasoning in the `reasoning_content` field + block-only content | drag | **yes** | — |
| c′ | reasoning field + prose around the block in the content (Jojo's composite live shape) | drag | **no** | `extract_proposal`: `prose_outside` |

Mechanisms, stated precisely:

- **The protocol note is NOT the defect.** It is appended
  for both target kinds — asserted on the recorded request
  bodies in the title-click and drag flows (the note rides
  the first user message whenever `target.selection` holds,
  and `selection_target()` sets that flag for the
  title-click's section selection exactly as for a drag).
- **Target classification is NOT the defect.** Both kinds
  reach `ai_note_proposal` as selection targets; with a
  laboratory reply (block only) both offered before the
  fix.
- **Reasoning delivery is NOT the defect.** In this
  codebase a reasoning model's thinking arrives as
  `reasoning` / `reasoning_content` SSE deltas, which the
  client routes to `AiEvent::Reasoning` → the session's
  `Outcome::ReasoningDelta` → the panel's own `Thinking`
  entry. The `Answer` entry — the only text the extractor
  reads — holds content only. That is why Jojo's panel
  showed `▸ thinking` as a separate collapsed segment:
  field-delivered reasoning never touches the extracted
  text. Think content delivered *inside* the content
  stream (`<think>` tags) is likewise handled, by
  `strip_think_blocks` (shape a).
- **No proposal is cleared early.** The clearing sites are
  all user-initiated (a new send's dispatch, Esc closing
  the panel, a conversation reset); the follow-selection
  path never touches the proposal, and a proposal set at
  completion is what the preview line reads.
- **The one defect is extraction's strictness.**
  `extract_proposal` required whitespace-only outside the
  fence (`prose_outside`). A real model answering a
  rewrite ask in chat shape — a lead-in line, the block, a
  closing remark — failed that one condition on both
  target kinds, and the failure was silent (Amendment 2's
  "it was just an answer"), so the feature read as unable
  to tell a modification request from a question. Jojo's
  pasted reply cannot rule out the second retained shape
  either (his paste ends mid-block; an unclosed fence
  failed the same silent way) — the fix covers both.

### The fix

- **The offer rule is relaxed** (`extract_proposal`, now
  returning a classified `ProposalExtraction`): after
  think-stripping, the reply is a proposal exactly when
  it contains **exactly one complete fenced block with
  non-whitespace content — regardless of prose elsewhere
  in the reply**. The original strictness goal (prose
  must never become file content) is preserved by
  construction: the landing only ever inserts the
  block's own lines into the buffer, so prose around
  the block has no path into the file — asserted by the
  landing pin (buffer contents are the section with
  only the block's lines spliced). Zero blocks, or two
  or more complete blocks (gev never guesses which is
  the replacement), still extract to nothing.
- **The retained failures are now visible.** When a
  selection-target reply carries exactly one fenced
  block but the offer still cannot be made, the panel
  names it instead of staying silent:
  - unclosed fence → `no draft — the reply's code block
    was cut off before it closed; ask again`
  - empty block → `no draft — the reply's code block
    was empty`
  Ordinary prose answers (no block) and multi-block
  replies stay silent — no notice, no offer, just an
  answer, as Amendment 2 intends.
- The plan's extraction description carries the dated
  note as **Amendment 3** (§3.5, relaxing rule 2).

### Changed pins, named

- `a8i_prose_and_multi_block_replies_offer_no_draft` →
  renamed `a8i_prose_only_and_multi_block_replies_offer_no_draft`:
  its **prose-around-one-block case asserted the old
  rule and is removed** (the case now lives, inverted,
  in `a8i_prose_around_one_block_offers_and_lands_only_the_block`);
  its **empty-block case moved** to
  `a8i_empty_block_names_the_failure_and_offers_nothing`,
  which also pins the new notice. The prose-only and
  two-blocks cases stand, the latter gaining a
  no-`no draft`-notice assertion (the guessing case
  stays silent).
- No other existing pin changed. All other A8i.1 pins
  green, unchanged.

### New tests (9, all gev-editor, all platform-independent)

- `a8i_title_click_think_tags_plus_block_offers_the_draft`
  (shape a × title click; the drag half was already
  pinned).
- `a8i_prose_around_one_block_offers_and_lands_only_the_block`
  (shape b × drag, prose before AND after; the landing
  asserts the buffer holds only the block's lines and
  the file is untouched before save).
- `a8i_title_click_prose_around_block_offers_the_draft`
  (shape b × title click; also asserts the protocol
  note on the recorded request).
- `a8i_reasoning_field_reply_offers_the_draft` (shape
  c × drag; asserts the Thinking entry exists, the
  note went out, the offer lands).
- `a8i_title_click_reasoning_field_reply_offers_the_draft`
  (shape c × title click).
- `a8i_reasoning_content_field_reply_offers_the_draft`
  (shape c via `reasoning_content`).
- `a8i_reasoning_field_and_prose_around_block_offers_the_draft`
  (shape c′ — Jojo's composite).
- `a8i_unclosed_fence_names_the_failure_and_offers_nothing`
  (drag + title click; notice pinned verbatim; Enter
  is a send again, not a landing).
- `a8i_empty_block_names_the_failure_and_offers_nothing`
  (notice pinned verbatim).

### Counts (Linux, decomposed; all suites green)

| Package | Lib/bin unit | Integration | Total | Δ vs `41a396d` |
|---|---:|---:|---:|---:|
| rrg (root) | 195 | 64 | 259 | — |
| gev-editor (tui) | 589 | 18 | **607** | **+9** |
| gev-ai (ai) | 285 | 22 | 307 | — |
| gev-cli (cli) | 88 | 57 | 145 | — |
| **Grand total** | | | **1318** | **+9** |

Expected Windows grand total **1312** (1303 + 9; every
new test is platform-independent — loopback stubs, temp
files, byte assertions; no platform-gated code added).

**Goldens: unchanged** (2/2). **PTY smoke: 67/67**
against the rebuilt release gev-editor.

**Footprint:** gev-editor release **53,697,528 B**
(+368 B vs A8i.1's 53,697,160 — the extraction
classification and the two notices). gev and rrg
untouched (this follow-up changes `tui/` only: 2 source
files, `tui/src/app/ai_panel.rs` and
`tui/src/app/tests.rs`).

### Jojo's retest (Windows)

Pull, rebuild, then repeat the exact first attempt:
title-click the function, ask `add a short comment at
top this function`. Expected now: when the reply
carries one fenced block — with or without chat prose
around it — the panel shows `draft ready` and Enter
lands the draft. If a reply's block is ever cut off
mid-fence, the panel now says so (`no draft — the
reply's code block was cut off…`) instead of leaving
the answer sitting in the chat unexplained.
