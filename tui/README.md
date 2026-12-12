# gev-editor — Glance, Edit, View

`gev-editor` renders rrg code outlines inline and leaves the final
frame in your terminal scrollback.

- **Glance** — fold and search a syntax-coloured outline.
- **Edit** — open a section with Enter and save it in place with Ctrl+S.
- **View** — switch to the comment outline with `m` or cycle themes with `t`.

See the [project README](https://github.com/black-ether/gev/blob/main/README.md#gev-editor--glance-edit-view)
for the full description.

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

Licensed under the Apache License, Version 2.0.
