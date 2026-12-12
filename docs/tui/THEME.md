# gev-editor highlight theme

`gev-editor`'s syntax-highlight colours (used for both expanded
body lines and section header rows — there is one shared
palette) can be overridden with a user theme file. With no
theme file, the built-in defaults apply and nothing about a
theme is shown anywhere.

## File location and resolution

The theme file is `theme.toml` in gev-editor's config
directory:

```
<home>/.config/gev/theme.toml
```

`<home>` is the first of these environment variables
that is set and non-empty:

1. `HOME` — the usual case on Unix;
2. `%USERPROFILE%` — Windows;
3. `%HOMEDRIVE%` + `%HOMEPATH%` combined — Windows,
   when `%USERPROFILE%` is unavailable.

Windows does not define `HOME` as an environment
variable (the `$HOME` PowerShell shows is a shell
variable, not an exported one), which is why the
Windows fallbacks exist; `%APPDATA%` is not used. If
none of the variables resolves, no file is looked for
and the defaults apply.

**First run creates the file.** If no `theme.toml`
exists at startup, the viewer creates it — directory
included — with a template that spells the built-in
defaults out in full (the same TOML as "The default
theme" below, plus the `[ui]` defaults) and documents
every setting's possible values in a comment block at
the end of the file. Creation happens only into
absence: an existing file is never overwritten, and if
creation fails (permissions, an unusable home) the
viewer quietly proceeds on the built-in defaults. A
file the viewer itself just created does not count as
your theme for that run — the run starts on the
`Default` preset (see "Presets" below); from the next
run on, the file is simply there, and editing it makes
it yours.

The file is read at startup, and the viewer keeps
watching it while it runs: edits are picked up live
(see "Presets" below — the file is the `Custom` preset).
Which preset is in effect announces itself in the
footer status line whenever you switch it with the `t`
key, and the choice is remembered across runs (see
"Remembered choices" below). The one theme problem the
viewer does announce is a file that does not parse at
all: the header line gains the badge
`  [theme: invalid, using defaults]` (see "Fallback
rules" below).

## Format

One `[highlight]` table. Keys are the lowercase group
names: `keyword`, `string`, `comment`, `function`, `type`,
`constant`, `property`, `variable`, `operator`, `tag`.
An optional `[ui]` table carries the viewer-chrome
settings — see "The `[ui]` section" below.

Each entry is either:

- a **colour** on its own — a colour-name string (see
  below), a bare integer `0`–`255` (an indexed colour), or
  a `"#rrggbb"` string (an RGB colour); or
- a **table** `{ color = …, italic = …, bold = … }`, where
  `color` takes the same colour forms and `italic` /
  `bold` are booleans.

An entry fully specifies its group's style: a bare-colour
entry carries no modifiers, and a table entry's missing
flags are `false`. Groups the file does not mention keep
their built-in defaults.

## The default theme

This TOML reproduces the built-in defaults exactly —
copy it as a starting point and change the entries you
care about:

```toml
[highlight]
keyword = "magenta"
string = "green"
comment = { color = "dark-gray", italic = true }
function = "blue"
type = "yellow"
constant = "cyan"
property = "light-blue"
variable = "default"
operator = "default"
tag = "red"
```

## Accepted colour names

The named ANSI colours:

```
black, red, green, yellow, blue, magenta, cyan, gray,
dark-gray, light-red, light-green, light-yellow,
light-blue, light-magenta, light-cyan, white
```

plus:

- `default` — no foreground colour (the terminal's own
  default), i.e. a plain style;
- a bare integer in `0`–`255` — an indexed (256-colour
  palette) colour, e.g. `keyword = 196` or
  `{ color = 196 }`;
- a `"#rrggbb"` string — an RGB colour, e.g.
  `keyword = "#ff8800"`.

Names are case-insensitive.

## The highlight `background` field

A table-form highlight entry may also carry a
`background` field, with the same colour grammar as
`color` (name, bare `0`–`255` integer, or `"#rrggbb"`):

```toml
[highlight]
comment = { color = "dark-gray", background = "#1a1a2e", italic = true }
```

It sets that group's background colour wherever the
group's style is painted. Two disciplines:

- Only the table form can carry a background — a
  bare-colour entry has no modifiers and no background.
- `background = "default"` names no colour, so the
  background stays unset (the terminal's own). A bad
  background value (unknown name, wrong type) invalidates
  the *whole entry*, exactly like a bad `color`: that
  group keeps its full default style, while valid
  sibling entries still apply.

In the terms this document uses for an entry, a group
with a background reads as `<fg> on <bg>` (followed by
any modifiers).

## The `[ui]` section — viewer chrome

The same file may carry a `[ui]` table controlling the
viewer's frame and footer (the "chrome pass"):

| Key | Values | Default | Meaning |
| --- | --- | --- | --- |
| `border` | `"rounded"`, `"plain"`, `"none"` | `"rounded"` | Frame drawn around the view. With a border, the file header moves into the top border's title and the content sits one cell in from each edge. `"none"` removes the frame entirely. |
| `accent` | any colour except `"default"` | `"light-blue"` | Colour of the border, and of the footer hint badges (badge text is black on the accent). Must name an actual colour: `"default"` is invalid here and falls back. |
| `background` | any colour, or `"default"` | unset | Background painted over the whole content area, including padded/empty cells past a line's text. `"default"` (or omitting it) leaves the terminal's own background. |
| `chrome_background` | any colour, or `"default"` | unset | Background for the chrome itself: the border block and the footer row. Independent of `background`. |
| `footer_hints` | `true` / `false` | `true` | Show the hint badges in the footer row (view mode: fold / edit / find / save / compact / comments / theme / quit; edit mode: save / discard / copy / cut), with the `line X / Y` position indicator right-aligned on the same row. A status message (e.g. `saved`, a discard prompt, or a toggle report such as `theme: Midnight` / `compact: on`) takes the footer's left side, with the indicator still right-aligned when it fits. The toggles always report themselves this way — `c` included, whose only other visible effect is root line rows appearing or disappearing, so on a file with no root lines the status is the only sign the keypress landed. |
| `hint_key` | a style (see below) | no override | Style of the badges' key segment (the `Ctrl+S` part), painted over the badge style. |
| `hint_label` | a style (see below) | no override | Style of the badges' label segment (the `save` part), painted over the badge style. |
| `search_match` | a style (see below) | black on yellow | Style of find matches (the `/` search) painted over a row's syntax colours. A present entry *replaces* the default entry wholesale rather than merging with it; painted over a row, the fields it sets win and the rest of the row's style shows through. |
| `search_current` | a style (see below) | black on orange (`#ffa500`) | Style of the *current* find match — the one the selection sits on — deliberately stronger than `search_match`. Same wholesale-entry rule. |
| `thinking` | a style (see below) | `#9a9a9a` + italic | Style of the AI panel's thinking text (the model's reasoning, under its `▸ thinking` header). A readable mid gray by default — deliberately not the deepest dim, which proved too dark to read on real terminals; italic keeps it distinct from answer text. Same wholesale-entry rule. |
| `hint_labels` | a `[ui.hint_labels]` table | no overrides | Replacement label text per hint id — see "Styling and renaming the footer hints" below. |

With `footer_hints = false` and no status message there
is no footer row at all — except in edit mode, where the
plain `EDIT — Ctrl+S save · Ctrl+Z undo · Esc exit` line still renders
exactly as it did before the chrome pass.

**Chrome-off equivalence.** `border = "none"` together
with `footer_hints = false` (and no backgrounds set)
reproduces the pre-chrome rendering byte-for-byte: the
header is the first row, rows start at column 0, and a
footer/status row appears only when a status does. This
is pinned by a unit test, not just by eye.

**Fallback discipline.** `[ui]` falls back per entry,
like `[highlight]`: unknown keys are ignored, and a
field with an invalid value (an unknown border name, a
non-boolean `footer_hints`, `"default"` for `accent`)
keeps its default while its valid siblings apply. A
`[ui]` that is not a table at all falls back to the UI
defaults alone — it does *not* invalidate the highlight
theme.

## Styling and renaming the footer hints

Each footer hint badge is two segments over the badge
base style (black on the accent colour): the **key**
(`Ctrl+S`) and the **label** (`save`). The two segments
can be styled separately, and the label text itself can
be renamed, all from `[ui]`:

```toml
[ui]
hint_key = { color = "white", bold = true }
hint_label = "dark-gray"

[ui.hint_labels]
quit = "exit"
fold = ""
```

- `hint_key` and `hint_label` each take the same style
  grammar as a `[highlight]` entry — a colour on its
  own, or a `{ color, bold, italic, background }`
  table. The style is painted *over* the badge base:
  only the fields it sets are overridden (a `hint_key`
  that sets only `bold` keeps the badge's black on the
  accent). A malformed entry keeps the no-override
  default, per the usual per-entry fallback.
- `[ui.hint_labels]` maps a hint id to its replacement
  label text. The ids are `fold`, `edit`, `find`, `ask`, `save`,
  `compact`, `theme`, `comments`, `quit` (view mode) and
  `save`, `discard`, `copy`, `cut` (edit mode). An empty string
  hides that hint's label — the key still shows.
  Unknown ids and non-string values are ignored.
- Only the label is adjustable. The key segment always
  names the real binding — these settings change how
  the hints look and read, never what the keys do.
- With none of the three present, the badges render
  exactly as they did before the settings existed
  (pinned by a unit test).

## An example theme

Paste-able starting point — a comment background tint
plus a `[ui]` section:

```toml
[highlight]
comment = { color = "dark-gray", background = "#1a1a2e", italic = true }

[ui]
border = "rounded"
accent = "light-blue"
background = "#101018"
chrome_background = "default"
footer_hints = true
```

## Presets — switching looks at runtime

The viewer holds a small set of named, complete looks
(highlight styles and `[ui]` chrome together) and
switches between them live: press **`t`** in view mode
to cycle to the next preset. The look swaps and redraws
immediately, and the status line names the preset landed
on (`theme: Midnight`). In edit mode `t` just types the
letter — there is no switching while editing. The
preset you land on is remembered across runs (see
"Remembered choices — `state.toml`" below); switching
itself never touches the theme file.

The cycle order is **Default → Midnight → Contrast →
Bare → Matrix → Custom** (and back to Default):

| Preset | The look |
| --- | --- |
| **Default** | Exactly the built-in theme: the default highlight colours, rounded border, `light-blue` accent, no background tints, footer hints on. |
| **Midnight** | A tinted dark look. `[ui]`: accent `#7aa2f7`, content background `#0f111a` (deep ink), chrome background `#171a2b`. Highlights lightened to read on the ink: keyword `light-magenta`, string `light-green`, comment `gray` + italic, function `#7aa2f7`, type `light-yellow`, constant `light-cyan`, property `light-blue`, tag `light-red`; variable/operator stay plain. |
| **Contrast** | High-contrast legibility: the vivid light variant of every colour, keyword `light-magenta` + **bold**, comment `gray` + italic, property/variable/operator `white`; accent `yellow`, rounded border, no background tints. |
| **Bare** | The default highlight colours with the chrome off: `border = "none"`, `footer_hints = false`, no tints — the pre-chrome shape, where a footer row appears only for a status message. |
| **Matrix** | Jojo's own theme as a built-in: keyword `white` + bold, string `gray`, comment `dark-gray` + italic, function `green` + bold, type `light-green`, constant `yellow` + bold, property `light-blue`, variable `white` + bold, operator plain, tag `red`; `[ui]`: `border = "none"`, accent `green`, no tints, footer hints on. |
| **Custom** | Whatever your `theme.toml` resolves to — the file described by the rest of this document. |

**Startup rule.** If a theme file exists at startup
(valid or not), the run starts on **Custom**; otherwise
it starts on **Default**. (A preset remembered in
`state.toml` takes precedence over this rule — see the
next section.) A file the viewer itself
just created from the template does not count as
existing for this rule — that first run starts on
**Default**, and the template joins the cycle through
the ordinary live-reload path once it is edited.
`Custom` is only in the cycle when a file exists (or
has existed — see below); with no file, `t` cycles the
built-in presets only.

**Live reload.** While the viewer runs it polls the
theme file (one stat every 500 ms — no watcher threads)
and re-resolves it into the Custom slot when it changes:

- On **Custom**, a valid edit applies immediately —
  colours, border, tints and all. On a built-in preset
  the slot updates silently, so cycling to Custom lands
  on the fresh file.
- An edit that **does not parse** keeps the last good
  look and raises the `[theme: invalid, using defaults]`
  header badge; fixing the file clears the badge and
  applies. (The badge's wording is the startup one; in
  this live case what is kept is the last good look, not
  the defaults — see the
  [historical addendum](https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/STEP-0-PLAN.md).)
- **Deleting** the file keeps the last good look and
  clears the badge; Custom stays in the cycle.
- A file **appearing** where none existed at startup
  joins the cycle from then on (silently, until you
  cycle to it).

## Remembered choices — `state.toml`

Alongside `theme.toml`, the config directory holds a
second file, `state.toml`, that the viewer writes
itself — you never need to edit it (it is plain TOML,
and editing it is harmless):

```toml
preset = "Matrix"
compact = true
comments = true
```

It records the three choices you make while viewing:
the active theme preset (the `t` key), compact mode
(the `c` key) and the comments view (the `m` key). The write is immediate — every change
is saved as it happens, so even a killed terminal
leaves the file current — and best-effort: a state
file that cannot be written never interrupts viewing,
and one that cannot be read is simply ignored.

**Startup precedence.** On an interactive run the
stored values win where they can:

- *Preset:* the stored preset starts the run when it
  names a known preset that is available — `Custom`
  counts only when a theme file exists. Otherwise the
  ordinary startup rule above applies (file → Custom,
  no file → Default). An unknown name in the file is
  ignored, and a file stating only some of the fields
  applies those fields and defaults the others.
- *Compact:* the stored value applies, except that an
  explicit `--compact` flag overrides it for that run
  — and the run then persists the value it actually
  used.
- *Comments:* the stored value applies only when the
  opened file can actually show a comments view — its
  language has a comment profile and it has at least
  three comment sections. Otherwise the run starts in
  the structure view and the stored value is left as it
  is, so it can still apply to the next file.

`--dump` runs neither read nor write
the state file. Deleting `state.toml` resets every
choice to the defaults; a corrupt one is ignored
entirely, with no badge and no fuss.

## Fallback rules

Nothing in the theme file can make the viewer fail or
panic; every problem degrades to defaults:

- **No file** → built-in defaults, and a template file
  is created at the checked path for next time (see
  "File location and resolution"). Nothing is shown in
  the viewer for this case.
- **Per-entry problems stay per-entry**: an unknown group
  name is ignored; an entry with an unknown colour name, a
  wrong-typed value (e.g. a boolean, or an integer outside
  `0`–`255`), or a malformed table keeps that group's
  default, while every other valid override in the file
  still applies. Per-entry fallbacks are not announced.
- **A file that does not parse as TOML at all** (or whose
  `[highlight]` is not a table) → all groups fall back to
  the defaults, and this one case *is* announced: the
  viewer's header line gains the badge
  `  [theme: invalid, using defaults]`.
