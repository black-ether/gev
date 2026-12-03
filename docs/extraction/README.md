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

## Module B — Comments

Interface:

```rust
let out = rrg::extract::extract_comments(source); // language from
// `source.language`, else inferred from `source.path`'s extension
```

`CommentExtraction` contains:

- `lines`: per-line `LineKind` (blank / code / comment / mixed) —
  the lexical record Module C reuses instead of re-scanning;
- `fragments`: every comment occurrence with its exact `raw_text`,
  cleaned `text_lines`, placement (standalone / leading / trailing /
  embedded), and semantic `roles`;
- `blocks`: standalone blocks (runs of consecutive standalone line
  comments, or one self-contained block comment) with cleaned
  first-sentence titles in the prototype's convention (first
  sentence, decoration stripped, 80-char cap; separator-only and
  bare-number blocks have no title);
- `section_candidates`: a titled block plus the following code
  associated with it — header grouping, range, following-code range,
  title-line indent, and an explicit-marker flag;
- `leading_code_range` / `unassociated_code_ranges`: code that no
  candidate claims.

Roles are non-exclusive: license header, file header, declaration
documentation, logical section marker, inline explanatory,
commented-out code (heuristic), ordinary.

The lexer is a per-language-profile state machine: comment markers
inside strings, template literals, raw strings, and common heredoc /
here-string forms are not comments; Python docstrings are code.
Two prototype behaviours are corrected, not reproduced (see the
compatibility report): candidates start at their own comment rather
than at line 1, and following-code association stops at a clear
dedent boundary instead of always running to the next marker or EOF.

