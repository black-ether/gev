# Independent extraction modules

This directory documents the library modules migrated incrementally
from the preserved Python prototypes in `reference/python-prototypes/`.

The modules are not rrg commands. They do not render terminal output,
choose a global outline depth, apply token budgets, call PREX or
Hermes, or return rrg's current `Section` type. A caller loads source
once, passes the same in-memory content to any extractors it needs,
and receives structured results.

## Shared conventions

All modules use `rrg::extract::SourceInput`:

- `content`: complete in-memory source text;
- `language`: an optional canonical language id such as `python` or
  `rust` where an extractor is language-sensitive;
- `path`: optional context only — extractors never load the path.

Coordinates are consistent across modules:

- line numbers are 1-based;
- `LineRange { start, end }` is inclusive at both ends;
- content is split with rrg's existing `rules::normalize_lines`, so a
  leading BOM is removed and CRLF / lone-CR endings are normalized
  before line numbers are assigned;
- byte offsets are not exposed, because normalization can change byte
  positions while line coordinates remain stable.

These conventions intentionally match the line coordinates in rrg's
existing `model::Section`. A future integration can map extraction
ranges and titles onto that representation without changing the
extractors. Any mapping to Hana's corrected structural representation
should likewise be an adapter: the corrected hierarchy may consume
heading/comment/CLI records as evidence, but these modules neither
construct nor mutate that hierarchy.

## Module A — Markdown

Interface:

```rust
let document = rrg::extract::extract_markdown(source);
let flat = document.selected_headings(None); // suggested level
let tree = &document.tree;                    // complete hierarchy
```

`MarkdownDocument` preserves every detected heading in source order.
Each `MarkdownHeading` contains:

- `level` (1–6) and cleaned `title`;
- `kind` (`atx` or `setext`);
- `heading_range` (the syntax lines);
- `section_range` (through the line before the next heading of the
  same or higher level, trailing blanks removed);
- `parent`, `children`, and hierarchy `depth` as indices/depth in the
  complete heading list.

The extractor recognizes ATX and Setext headings, skips YAML front
matter, and ignores headings inside fenced code blocks. The suggested
initial level is the shallowest level with more than one heading,
falling back to the shallowest level present. Suggestion and explicit
level selection are views over the result; they never discard the
complete hierarchy.

A development probe can print the structured result for validation:

```sh
cargo run --example extraction_probe -- markdown <file>
```

It is a test harness, not a proposed rrg command.
