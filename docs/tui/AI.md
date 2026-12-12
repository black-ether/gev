# gev-editor's AI ask panel

Press `a` in view mode (structure or comments view) and a
conversation panel opens at the bottom of the frame: ask
about the file you are looking at and the model answers in
the panel, fetching more of the file itself when what it
was given is not enough. The AI is a guest in
the viewer: **with no AI configured, gev-editor behaves exactly
as it did before the feature existed** — same rendering,
same keys, and `a` opens a panel that explains what is
missing. Nothing about the outline, the editor, or any
file on disk ever depends on it.

## Configuration: `~/.config/gev/ai.toml`

On its first interactive run gev-editor creates
`~/.config/gev/ai.toml` from a commented template (the
same pattern as `theme.toml`; an existing file is never
overwritten). Providers are a list — each entry names
an endpoint, the environment variable holding its key,
and a default model:

```toml
[[providers]]
name = "OpenRouter"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"
model = "google/gemma-4-31b-it:free"
```

| Field | Meaning |
|---|---|
| `name` | Shown in the panel's provider switcher. Must be unique in the list. |
| `base_url` | The provider's API root. Any OpenAI-shaped chat-completions endpoint works. |
| `api_key_env` | The **name of the environment variable** holding the API key. The key itself never goes in this file. `""` means a keyless endpoint (a local server, a stub). |
| `auth` | Optional: how the provider authenticates — `"env"` (the key comes from the variable `api_key_env` names), `"stored"` (the key is held by the shared credential store, gevcard), or `"none"` (no key is sent). When absent, the method is derived from `api_key_env`: non-empty means `"env"`, empty means `"none"` — so files written before `auth` existed keep their exact meaning. An unrecognized value is an error: the entry is ignored and the panel says so. |
| `credential` | The stable identifier naming this provider's credential in the gevcard store. Required when `auth = "stored"` (a stored entry without one is rejected, like an invalid `auth`); a reference only — never a key. |
| `model` | The provider's default model slug, sent verbatim. May be left empty and picked later in the panel. |

Each provider uses exactly the one method its `auth`
selects — there is no fallback between methods: an
`env` provider whose variable is unset never borrows
a stored key, and a `stored` provider never reads an
environment variable. A `stored` provider reads its key
from gevcard using its `credential` reference.

**A rejected provider you selected blocks sending.**
If the provider you selected — by a remembered panel
choice or by the `provider` selector below — is one
of the rejected entries, gev-editor does not quietly use
another provider in its place: sending is blocked
(no request goes to any endpoint, including the
built-in OpenRouter default) until you repair the
entry or explicitly choose a different provider in
the switcher. A selected provider that is simply
absent — deleted or renamed, not rejected — still
falls back to another provider as before, and the
panel now names the substitute when that happens.

Two optional top-level fields sit outside the list:
`provider = "<name>"` chooses which provider is active
when no panel choice has been remembered, and
`system_prompt_extra` is your own instructions, layered
on top of gev-editor's fixed protocol core (see below). A
third, `log_dir = "<path>"`, opts into research
logging (see *Research logging* below). A fourth,
`context_policy = "view" | "folded" | "full"`,
chooses what the first message of a conversation
contains (see *What the model is given* below):
`"view"` — the default — sends your current folded
view alone, with no cursor target at all; `"folded"`
adds the cursor's section as a reference; `"full"`
keeps the original outline-plus-source assembly as a
baseline for comparison. An absent or unrecognised
value means `"view"`.

**The Phase-1 flat shape still works.** An `ai.toml`
with only the old top-level `base_url` / `model` /
`api_key_env` fields is treated as a single provider —
named `OpenRouter` when its endpoint is OpenRouter's,
else `default` — with the same per-field defaults as
before. Nothing needs migrating.

**Panel choices live in `state.toml`, not here.**
Switching provider or model in the panel never
rewrites `ai.toml`: the active provider's name and a
per-provider model override are remembered in
`~/.config/gev/state.toml` and beat this file's values
until you change them (delete those lines there to fall
back). The one write gev-editor ever makes to `ai.toml` is
appending a new `[[providers]]` entry when you add a
provider in the panel — append-only, and only when the
file's shape makes it provably safe; otherwise the new
provider is stored in `state.toml` instead and the
panel says so.

If the active provider's `api_key_env` names a variable
that is not set, the panel still opens — the switcher
must stay reachable — with a notice inside naming the
variable and this file; the title shows `key not set`,
and sending is refused until the key exists or you
switch provider. Edits to `ai.toml` take effect the
next time the panel opens.

## The panel

- `a` opens it (about 40% of the frame height); Esc
  closes it. The conversation is kept **in memory, per
  file, for the session only** — reopening with `a`
  restores it, with one exception: reopening *through
  a selection* whose lines differ from the ones the
  conversation was started with starts a fresh
  conversation on the new selection (see *What the
  model is given*). Quitting gev-editor, or the file changing
  on disk under a reload, ends it. (Your provider/model
  *choices* are remembered across runs — see
  Configuration — but never the conversation itself.)
- The panel title is a **provider · model chip**:
  click it, or press **Ctrl+P**, to open the switcher —
  a dropdown inside the panel listing the providers
  (the active one marked, `key not set` flagged), a
  `+ add provider…` row, and the active provider's
  models fetched live from its `GET /models` — each
  with its context length when reported and a `FREE`
  tag for zero-priced or `:free` models. ↑/↓ + Enter
  picks, Esc closes, typing filters the model list. A
  failed fetch shows the error and the current model
  only. While a request is streaming, switching is
  disabled (finish or cancel first). Picking a model
  remembers it per provider in `state.toml`.
- The `+ add provider…` row opens a small form —
  Name, Base URL, API key env var, Model (Tab cycles,
  Enter advances/confirms, Esc cancels). The form
  collects the env var's **name, never the key**; a
  provider whose variable is unset saves fine and
  shows `key not set` when selected.
- **Selecting text:** gev-editor captures the mouse, but a
  drag (press, move, release) in the panel selects the
  rendered transcript text, and **Ctrl+C** copies it
  (via OSC 52) with a `copied N chars` status. The
  same drag-select + Ctrl+C works in the outline in
  view mode. A plain click keeps its old behaviour
  exactly; Esc, scrolling, or any action clears the
  selection. Your terminal's own selection also still
  works — Shift+drag in Windows Terminal, for example —
  since that happens outside gev-editor entirely.
- **Asking about a selection:** with a selection
  active in the outline, pressing `a` — or
  **right-clicking inside the selection** — opens
  this panel with the selected lines as the context
  instead of the cursor's section (see *What the
  model is given*). `a` is the one key that does not
  clear the selection first; the highlight stays in
  the outline while the panel is open, marking what
  was sent. A right-click anywhere else does nothing.
- Type the question in the input line at the panel's
  bottom and press Enter. An empty question asks
  "Explain this section." — "Explain these lines."
  when the target is a selection, and, under the
  `view` context policy with no selection, "Explain
  this file."
- Above the input, a muted **preview line** names
  exactly what a send would carry: the target, its line
  range, the estimated token count (a chars/4 estimate,
  always an estimate), and the destination —
  `section impl App › handle_key · lines 412–489 · ~1.2k tokens → <model> @ openrouter.ai`.
  A selection target reads
  `selection · lines 559–601 · 43 lines · ~1.2k tokens → <model> @ openrouter.ai`.
  Under the `folded` context policy the preview names
  the policy and the view instead:
  `folded view · 128 rows · target: section impl App > handle_key (reference only) · ~1.2k tokens → <model> @ openrouter.ai`,
  and a selection reads
  `folded view · 128 rows · selection · lines 559–601 · 12 of 43 lines attached · ~1.2k tokens → <model> @ openrouter.ai`
  — the attach count is what remains after the lines
  the view already shows are deduplicated away.
  Under the `view` policy there is no target segment
  at all without a selection —
  `folded view · 128 rows · ~1.2k tokens → <model> @ openrouter.ai`;
  a selection reads exactly as under `folded`.
- **Soft cap:** a request estimated over ~8,000 tokens
  is not sent on the first Enter — the preview line
  shows the overage and a second Enter sends anyway.
- While a request streams, the panel title says so and
  **Esc cancels**: the partial answer stays in the
  transcript, marked `(cancelled)`. Otherwise Esc
  closes the panel.
- **↑/↓** scrolls the transcript by one line and **PgUp/PgDn**
  scrolls it by one visible page. Scrolling to the bottom
  resumes following the stream.
- **Alt+PgUp/Alt+PgDn** scrolls the code viewer by one page
  while keeping the current code selection and AI input in place.
  The mouse wheel scrolls the pane under the pointer. Each pane
  shows its own right-hand scrollbar when there is more to read.
- The model's **thinking** (its reasoning channel, when
  the provider returns one) renders under a one-line
  `▾ thinking` header, expanded while it streams and
  collapsed to `▸ thinking` when the answer completes.
  Enter on an empty input, or a click on the header,
  re-expands it. Thinking text takes the theme's
  `[ui] thinking` style (see `docs/tui/THEME.md`) — a
  readable mid gray, italic, by default; restyle it
  there if your terminal wants it brighter.
- Answers render as wrapped plain text (code fences stay
  readable; there is no markdown rendering in v1). A
  muted **usage line** closes each answer: tokens in/out
  from the provider's usage report, plus the cost when
  the provider reports one (OpenRouter does); otherwise
  a local estimate, labelled `(estimate)`.

## What the model is given

Whether the cursor means anything depends on the
**context policy** (below). Under the default,
`view`, it means nothing: no target is taken from
the cursor, a click or a cursor move never reaches
the payload, and without a selection the question
is treated as concerning the document as a whole.
Under `folded` and `full`, **the cursor is the
pointer**: the target is the section at the cursor
— or, when the cursor sits on uncovered root lines,
the contiguous gap block around them; in the
comments view it is the comment section at the
cursor.

A **text selection in the outline is the one
explicit target every policy honours** (under
`folded` and `full` it overrides the cursor):
asking with one active (press `a`, or
right-click inside the selection) makes the selected
lines the target. The selection is over rendered
rows, so it is first expanded to **whole source
lines** — each selected row contributes its line; a
*folded* section header contributes the section's
**full range** (the header stands for the whole
section), an expanded header only its own line.
Overlapping or touching ranges merge; if disjoint
ranges remain, each is sent as its own fenced block
under a `Lines a–b:` label. The target is
**snapshotted when the panel opens** — changing or
clearing the selection afterwards never reaches into
the open conversation, and a fresh conversation
re-snapshots. The snapshot also decides what a
selection-triggered reopen does to a kept
conversation: the *same* selection (the same merged
line ranges) reopens it untouched, a *different*
selection discards it and starts fresh on the new
lines, and a conversation whose target is a section
or gap block always counts as different. A plain `a`
with no selection never compares — it simply
reopens what is there. Under the `full` context
policy the outline still rides along: when
the whole selection sits inside one section, that
section's header takes the `>>> ` marker, and the
`Target:` line reads e.g.
`Target: selection, lines 559–601 (in impl App > handle_key)`;
a selection spanning sections gets no marker and no
container. This works the same in the comments view,
where the rows are comment sections.

What the first message of a conversation contains
depends on the **context policy** — `context_policy`
in `ai.toml`, read when the conversation starts.

**`view` (the default)** — the model is given what
you are looking at, and nothing else:

- the **current folded view**, exactly as under
  `folded` below — every row of the folded document,
  expanded content expanded, collapsed content
  collapsed, no separate outline;
- for a **selection** target, the selection's
  `Target:` line and its deduplicated source,
  exactly as under `folded`;
- your question.

There is no `Target:` line for the cursor, no
cursor-section reference, and no attached cursor
source: without a selection, the question concerns
the document as a whole, and anything the model
needs beyond the visible rows it fetches with NEED.

**`folded`** — the model is given what
you are looking at, plus the cursor named:

- the **current folded view** of the active view
  (structure or comments): every row of the folded
  document — not just the scroll viewport, and never
  width-clipped — one line per row in the outline's
  style (a section header as its line range and
  title, a source line as its line number and text).
  Expanded sections contribute their visible body
  rows; collapsed sections contribute only their
  header row. No separate outline is attached — the
  view replaces it;
- a `Target:` line naming the cursor's section (or
  gap block) and its line range **as a reference
  only** — its source is *not* attached, even when
  the section is collapsed; when every line of the
  target is visible in the view, the line says so
  (`It is visible in the view above`). A cursor on
  the file-header row targets the file itself (its
  name and total line count), again with no source;
- for a **selection** target, the `Target:` line
  names the selection's ranges as under `full`, and
  the attached source contains **only the selected
  lines the view does not already show** (line-level
  dedupe): selecting visible lines attaches nothing,
  and selecting a folded section's header attaches
  its hidden lines — each selected line reaches the
  model exactly once;
- your question.

**`full` (the baseline)** — the original assembly,
kept unchanged for comparison:

- the file's complete outline hierarchy, with the
  target section's line marked by a `>>> ` prefix;
- a `Target:` line — the breadcrumb path and line
  range;
- the target's full source, in a fenced block;
- your question.

Under any policy, follow-up questions are sent
bare, with the conversation history carrying the
context, and the token soft cap applies to the first
message as assembled (view plus any attached block,
under `view` and `folded`). The whole file's source is never
sent up front — that is what the fetch loop is for.

The system prompt has two layers: your
`system_prompt_extra` (if any) on top of a **fixed
protocol core** gev-editor always appends — the context
format, the marker conventions, the NEED syntax below,
and the instruction to ask rather than guess. The
core's context-description paragraph matches the
policy: under `view` it tells the model it is
seeing your current folded view of the whole file,
that no target is marked and the question concerns
the document as a whole unless a selection is
attached, and that collapsed sections appear as
header lines only, their bodies not in its context;
under `folded` it describes the same view with the
target as a reference the model must fetch before
answering about it;
everything else in the core — the NEED syntax, the
fetch rules — is identical under all three policies. The
core is not editable in v1: editing it away would
break the fetch loop silently. The system prompt
stays stable across a conversation (per-request
material rides in the messages), which is also what
provider prompt caching wants.

## The NEED fetch loop

One section is often not enough to answer. When the
model needs more of the file, it replies with exactly
one request line instead of guessing:

```
NEED: lines <a>-<b>
NEED: section "<breadcrumb path>"
NEED: find "<term>"
```

gev-editor scans each completed reply for a NEED line; a reply
containing one is treated as a request, not an answer.
gev-editor fetches the chunk **locally, from the current file
only** (no network), appends it to the conversation as
a labelled message (`[gev fetched: …]`, lines numbered),
shows a notice in the transcript (`fetching lines
500–560 · +38 lines`), and resends. Every fetch is
visible; nothing is fetched silently. At most **four
fetch rounds per question** — after that the model is
told to answer with what it has and say what it could
not verify. Fetched chunks stay in the conversation
history.

This is a plain-text convention, not native tool
calling, so it works on any chat model — including
free-tier models with no tool-use support. It is a
convention, not a guarantee: a weak model may malform a
request or never ask. The parser is lenient about
quoting and spacing, the round cap bounds the cost, and
the transcript shows every fetch, so a misbehaving loop
is visible rather than silent.

## Asking for a rewrite: selection-based AI editing

The panel is also how you ask the model to *change*
code. Select the lines you want changed — drag over
them, or double-click a section's title text to select the
whole section — then open the panel and ask in plain
words ("rewrite this to use iterators", "add a short
comment at the top of this function"). There is no
separate edit mode or extra shortcut: the same ask,
with a selection attached.

When a selection is attached, gev-editor quietly adds a note
to the request asking the model to answer with the
complete replacement for the selection as a single
fenced code block. If the reply contains exactly one
complete fenced block, the replacement **lands in the
section editor as a draft** the moment the reply
finishes — spliced over exactly the lines you
selected, nothing more. (If you are already typing a
follow-up when the reply finishes, the draft waits
instead, and pressing Enter on the empty input lands
it.) Prose around the block stays in the chat; only
the block's own lines are ever inserted. A reply with
no block, two blocks, or a cut-off block lands
nothing — it is simply an answer, and when a block
was present but unusable the panel says why.

A landed draft is an ordinary unsaved edit, with the
ordinary protections:

- The file on disk does not change until you press
  **Ctrl+S** in the editor. **Esc** discards the draft
  untouched, and **Ctrl+Z** undoes it — including after
  a save.
- If the reply's block looks wider than your selection
  (its edges repeat the lines next to the selection),
  the draft's status line warns you to check for
  duplicated lines before saving.
- The selection must be one contiguous range inside
  one section. A cross-section selection is refused
  before anything is sent, and editing is not
  available in the comments view.
- The model never writes the file itself: it proposes
  text, and gev-editor applies it only into the editor buffer
  you then review.

## Research logging (opt-in, off by default)

For research on how the ask loop behaves, gev-editor can
record each AI session to disk. It is **off unless a
log directory is configured** — `log_dir = "<path>"`
in `ai.toml`, or the `GEV_AI_LOG_DIR` environment
variable (which wins when both are set; relative
paths resolve against the current directory). With
nothing configured, no logger exists and nothing in
this section happens. When it is on, opening the
panel adds one transcript line —
`research logging on → <session dir>` — and each run
writes a session directory
`<log_dir>/<YYYYMMDD-HHMMSS>-<session-id>/`:

- `events.jsonl` — one JSON object per event, each
  carrying `ts` (UTC, millisecond precision),
  `session_id`, and `kind`:
  - `session_start` — the gev-editor version, the file under
    view (path + language), and the effective
    configuration: provider, `base_url`, model, the
    key env var's **name** and whether it is set, the
    `system_prompt_extra` text, the effective
    `context_policy`, the fixed request parameters,
    the token soft cap, the NEED round cap.
  - `turn_start` — the original question, verbatim,
    and the target descriptor (kind — section,
    selection, gap, or document; a `view`-policy ask
    with no selection is a document ask, with no
    ranges and no breadcrumb).
  - `request_start` — provider, model, and a payload
    reference for the complete outbound request body,
    with its byte length and SHA-256.
  - `request_end` — the outcome (`completed`,
    `error`, `cancelled`), HTTP status, duration and
    time to first token, the provider's usage object
    **verbatim** (cache and reasoning token fields
    included when the provider reports them), the
    error text when failed, and a reference to the
    response sidecar: the complete assembled response
    — content, reasoning, the raw `NEED:` line when
    the reply was one — marked `partial` when the
    stream ended early.
  - `retrieval` — one per NEED fetch: the request
    (kind + argument, plus the raw reply line), a
    reference to a sidecar holding the complete
    fetched text exactly as appended to the
    conversation, the line count, and the fetch
    duration.
  - `turn_end` — the outcome (`answered`, `error`,
    `cancelled`, `cap_stopped`) and the turn's
    aggregates: request and NEED-round counts, summed
    usage (input/output, cache-read/write and
    reasoning tokens when reported, cost), total
    duration, fetched lines/bytes.
  - `turn_amend` — appended only when a request or
    retrieval lands after its turn already ended
    (possible when a conversation is cleared
    mid-stream, so the in-flight record arrives after
    `turn_end`): the turn's corrected cumulative
    totals — the same aggregate fields as `turn_end`
    — with `reason` (`late_request_end` or
    `late_retrieval`). Earlier events are never
    rewritten, and the session totals include the
    correction.
  - `session_end` — turn/request totals and the
    count of log writes that failed (`log_errors`).
    Written on exit, best-effort.
- `payloads/` — the sidecar files the events
  reference (`t<turn>-r<request>-request.json`,
  `…-response.json`, `t<turn>-ret<n>-result.txt`).
  Request bodies are the exact bytes sent, never a
  re-serialisation.

The log is a research record, separate from the
conversation: the panel never reads it. **The API
key is never recorded** — headers are not stored at
all, and as a safety net the logger scrubs any
occurrence of the key's value out of every event and
payload before writing (a question that pastes the
key is recorded with `[redacted]` in its place).
The marking is explicit: an event whose own line was
scrubbed carries a `redactions` count, and an event
whose payload sidecar was altered by scrubbing
carries `redacted: true`; when nothing was scrubbed,
neither field appears.
Log writes are best-effort: an I/O error is counted
and swallowed, and never affects a request, the
panel, or gev-editor's exit.

## Privacy, plainly

- What is sent, per conversation: the system prompt,
  your questions, and the context the policy selects —
  under `view`, your current folded view alone (plus
  any selected lines the view does not show); under
  `folded`, the view plus a reference to the target;
  under `full`, the file's
  outline and the target section's source — plus any
  chunks the model fetches through the NEED loop. All
  of it goes to the `base_url` in `ai.toml`, and
  nowhere else.
- The API key is read from the environment variable
  `api_key_env` names, at send time. It is never
  written to a config file, never logged, and never
  placed in a prompt.
- Conversations live in memory only — no transcript
  files, ever, unless you opt into research logging
  (above), which is off by default and writes only
  where you point it. What *does* persist (in
  `state.toml`) is your provider/model choice:
  provider names, model ids, and the names of key
  environment variables. Never a key, never a
  question, never an answer.
- Requests run on a background thread; the viewer never
  blocks on the network, and any failure (no network, a
  401, a 429 from a free-tier limit) degrades to a
  message in the panel. The viewer itself keeps working
  exactly as before.
