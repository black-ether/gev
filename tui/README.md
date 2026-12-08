# gev — Glance, Edit, View

`gev` is the companion terminal viewer for
[rrg](https://github.com/black-ether/rrg) code outlines. It renders
inline in your terminal — no full-screen takeover, and the final
frame stays in your scrollback when you quit.

- **Glance** — the folded outline of a file, foldable by mouse or
  arrow keys, with syntax colour throughout. `/` finds text across
  the whole file, expanding sections as it jumps between matches.
- **Edit** — press Enter on any section to edit just that section;
  Ctrl+S saves in place, byte-preserving outside the section.
  `gev-editor new <path>` starts a new file the same way (it is created
  on disk at the first save).
- **View** — press `m` to flip to the file's comment structure:
  section banners and doc comments as a foldable outline of their
  own. Themes: six presets cycled live with `t`, or your own theme
  file at `~/.config/gev/theme.toml`; gev remembers your preset,
  compact-mode and comments-view choices between runs.

## Install

```sh
cargo install gev
```

## Usage

```sh
gev-editor <file>        # view a file's outline
gev-editor new <path>    # start a new file
gev-editor --help        # the full key reference
```

Configuration lives in `~/.config/gev/` (`theme.toml` and
`state.toml`), documented in the repository's
`docs/tui/THEME.md`.

## License

Licensed under either of Apache License, Version 2.0 or MIT
license at your option.
