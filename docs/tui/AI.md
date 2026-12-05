# gev's AI ask panel

Press `a` in view mode (structure or comments view) and a
conversation panel opens at the bottom of the frame: ask
about the section at the cursor and the model answers in
the panel, fetching more of the file itself when the
section it was given is not enough. The AI is a guest in
the viewer: **with no AI configured, gev behaves exactly
as it did before the feature existed** — same rendering,
same keys, and `a` simply shows a setup notice. Nothing
about the outline, the editor, or any file on disk ever
depends on it.

## Configuration: `~/.config/gev/ai.toml`

On its first interactive run gev creates
`~/.config/gev/ai.toml` from a commented template (the
same pattern as `theme.toml`; an existing file is never
overwritten). The fields:

| Field | Default | Meaning |
|---|---|---|
| `base_url` | `https://openrouter.ai/api/v1` | The provider's API root. Any OpenAI-shaped chat-completions endpoint works. |
| `model` | `google/gemma-4-31b-it:free` | The model slug, sent verbatim. The default is a current OpenRouter free-tier model. |
| `api_key_env` | `OPENROUTER_API_KEY` | The **name of the environment variable** holding the API key. The key itself never goes in this file. Set it to `""` for a keyless endpoint (a local server, a stub). |
| `system_prompt_extra` | *(empty)* | Your own instructions, layered on top of gev's fixed protocol core (see below). |

If `api_key_env` names a variable that is not set when
you press `a`, the panel does not open; a status line
names the config file and the variable instead. Edits to
`ai.toml` take effect the next time the panel opens.

## The panel

- `a` opens it (about 40% of the frame height); Esc
  closes it. The conversation is kept **in memory, per
  file, for the session only** — reopening with `a`
  restores it; quitting gev, or the file changing on
  disk under a reload, ends it. Nothing is written to
  disk.
- Type the question in the input line at the panel's
  bottom and press Enter. An empty question asks
  "Explain this section."
- Above the input, a muted **preview line** names
  exactly what a send would carry: the target, its line
  range, the estimated token count (a chars/4 estimate,
  always an estimate), and the destination —
  `section impl App › handle_key · lines 412–489 · ~1.2k tokens → <model> @ openrouter.ai`.
- **Soft cap:** a request estimated over ~8,000 tokens
  is not sent on the first Enter — the preview line
  shows the overage and a second Enter sends anyway.
- While a request streams, the panel title says so and
  **Esc cancels**: the partial answer stays in the
  transcript, marked `(cancelled)`. Otherwise Esc
  closes the panel.
- ↑/↓ and PgUp/PgDn (or the mouse wheel) scroll the
  transcript; scrolling back down to the bottom resumes
  following the stream.
- The model's **thinking** (its reasoning channel, when
  the provider returns one) renders dimmed under a
  one-line `▾ thinking` header, expanded while it
  streams and collapsed to `▸ thinking` when the answer
  completes. Enter on an empty input, or a click on the
  header, re-expands it.
- Answers render as wrapped plain text (code fences stay
  readable; there is no markdown rendering in v1). A
  muted **usage line** closes each answer: tokens in/out
  from the provider's usage report, plus the cost when
  the provider reports one (OpenRouter does); otherwise
  a local estimate, labelled `(estimate)`.

## What the model is given

The **cursor is the pointer**. The target is the section
at the cursor — or, when the cursor sits on uncovered
root lines, the contiguous gap block around them; in
the comments view it is the comment section at the
cursor.

The first message of a conversation contains:

- the file's folded outline, with the target section's
  line marked by a `>>> ` prefix;
- a `Target:` line — the breadcrumb path and line
  range;
- the target's source, in a fenced block;
- your question.

Follow-up questions are sent bare, with the
conversation history carrying the context. The whole
file's source is never sent up front — that is what the
fetch loop is for.

The system prompt has two layers: your
`system_prompt_extra` (if any) on top of a **fixed
protocol core** gev always appends — the context
format, the marker conventions, the NEED syntax below,
and the instruction to ask rather than guess. The core
is not editable in v1: editing it away would break the
fetch loop silently. The system prompt stays stable
across a conversation (per-request material rides in
the messages), which is also what provider prompt
caching wants.

## The NEED fetch loop

One section is often not enough to answer. When the
model needs more of the file, it replies with exactly
one request line instead of guessing:

```
NEED: lines <a>-<b>
NEED: section "<breadcrumb path>"
NEED: find "<term>"
```

gev scans each completed reply for a NEED line; a reply
containing one is treated as a request, not an answer.
gev fetches the chunk **locally, from the current file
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

## Privacy, plainly

- What is sent, per conversation: the system prompt,
  the file's outline, the target section's source, any
  chunks the model fetches through the NEED loop, and
  your questions — to the `base_url` in `ai.toml`, and
  nowhere else.
- The API key is read from the environment variable
  `api_key_env` names, at send time. It is never
  written to a config file, never logged, and never
  placed in a prompt.
- Conversations live in memory only. gev writes
  nothing about them to disk — no transcript files, no
  state entries.
- Requests run on a background thread; the viewer never
  blocks on the network, and any failure (no network, a
  401, a 429 from a free-tier limit) degrades to a
  message in the panel. The viewer itself keeps working
  exactly as before.
