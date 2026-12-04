# rrg-view highlight theme

`rrg-view`'s syntax-highlight colours (used for both expanded
body lines and section header rows — there is one shared
palette) can be overridden with a user theme file. With no
theme file, the built-in defaults apply and nothing about a
theme is shown anywhere.

## File location and resolution

The theme file is `theme.toml` in the `rrg` config
directory:

```
<home>/.config/rrg/theme.toml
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

The file is read once at startup. To see the theme
currently in effect (and where it came from), run:

```
rrg-view --theme
```

When no file was loaded, `--theme`'s first line says
why: it names the path that was checked and held no
`theme.toml` (e.g. `theme: built-in defaults
(no theme.toml at C:\Users\ncode\.config\rrg\theme.toml)`),
or reports that no home directory could be resolved.

## Format

One `[highlight]` table. Keys are the lowercase group
names: `keyword`, `string`, `comment`, `function`, `type`,
`constant`, `property`, `variable`, `operator`, `tag`.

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

## Fallback rules

Nothing in the theme file can make the viewer fail or
panic; every problem degrades to defaults:

- **No file** → built-in defaults. Nothing is shown in
  the viewer, but `rrg-view --theme` names the path it
  checked (or reports that no home directory could be
  resolved) — a theme file is never silently ignored.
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
  `  [theme: invalid, using defaults]`, and
  `rrg-view --theme` says so on its source line instead of
  hiding it.
