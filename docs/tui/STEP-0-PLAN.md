# rrg TUI — Step 0 Plan: view-only, simple, clickable

Status: **plan for review — no implementation yet.**
Branch: `feature/tui-viewer`, based on `origin/fix/structural-reliability` @ `22e451e`
(Hana's corrected structural parser line, fetched 2026-12-03).
Working name for the binary: `rrg-view`.

## Goal

Open one source file and see rrg's folded outline instead of the raw text:
sections start collapsed, a click (or a key) expands a section to reveal its
body lines and child sections, and expanded code is syntax-highlighted.
Progressive disclosure as the primary reading mode — the outline *is* the
document.

## Non-goals (Step 0)

- No editing of any kind (double-click is reserved for a later step's edit
  mode; in Step 0 it behaves like a single click).
- No file tree, no multiple files, no search, no configuration, no themes
  beyond one default.
- No changes to rrg's parser, Section model, renderer, or CLI.
- No use of the extraction modules yet (Markdown/comment lenses are a
  natural later step; the established decision to keep the representations
  distinct is preserved by making the outline a pluggable provider behind
  the view model, with rrg's native Section tree as the Step 0 provider).

## Where the code lives

A standalone crate in `tui/` with its own `Cargo.toml`, depending on the
rrg library by path (`rrg = { path = ".." }`). It is **not** a workspace
member and modifies **zero** pre-existing files: rrg's own build, binary,
and dependency pins are untouched, and the prototype can be deleted by
removing one directory.

New dependencies (tui crate only, pinned exactly, following the repo's
DECISION.md convention): `ratatui`, `crossterm`. Tree-sitter highlighting
reuses the grammar crates rrg already pins, at the same versions.

## Architecture

Hand-rolled Elm-style loop on ratatui — a `Model`, an `update(msg)`
function, and a `draw(frame)` function. No TUI framework dependency:
the state is small enough that Bubble Tea-style architecture would buy
little, and ratatui's immediate-mode rendering gives direct control over
the visible-rows-only drawing this design relies on.

**View model.** Built from two inputs the library already produces:
`&[Section]` (kind, description, `start_line`/`end_line`, `children`,
`members`) and the file's source lines. A row is either a section header
(depth + index path + expanded flag) or a body line (line number) of an
expanded section. Fold state is a set of expanded index paths. The
visible-row list is recomputed from the tree + fold state on every state
change — cheap at these sizes, and it keeps exactly one source of truth.

**Rendering.** Only visible rows are drawn. Body lines are sliced from
the in-memory file lines by the section's line range — Step 0 works
entirely in line coordinates, so the open normalized-vs-original
byte-coordinate question does not block it (no byte splicing happens in a
viewer).

**Highlighting.** Tree-sitter highlight queries for the file's language,
applied to visible body lines only. Languages without an available
highlight query fall back to plain text — highlighting is an enhancement,
never a gate.

## Interactions

| Input | Action |
| --- | --- |
| Click section header | Toggle expand/collapse |
| Click body line | Move selection |
| Mouse wheel | Scroll |
| ↑ / ↓ | Move selection |
| Enter or → | Expand selected section |
| ← | Collapse selected section |
| PgUp / PgDn, g / G | Page / jump |
| q | Quit (terminal always restored, including on error) |

Every mouse action has a keyboard equivalent; nothing is mouse-only.

## Acceptance criteria

1. `rrg-view <file>` opens the file collapsed to its top-level sections.
2. Clicking (or Enter on) a section expands it in place: body lines and
   child section headers appear, in source order, with correct line
   numbers.
3. Expanded code is syntax-highlighted for languages with highlight
   queries (at minimum Rust, Go, Python, PowerShell-via-lexer where
   available); other files render plainly without error.
4. Wheel and keyboard scrolling work on a file much larger than the
   screen (test: pp.ps1, ~3,000 lines).
5. Quit restores the terminal cleanly (no raw-mode residue) on both the
   happy path and an induced error.
6. The row-model (tree + fold state → visible rows) is covered by unit
   tests that run without a terminal.

## Risks and unknowns

- Highlight-query availability varies across the pinned grammar crates;
  the per-language fallback above absorbs this, but the exact Step 0
  language set will be confirmed at implementation start.
- Mouse behaviour under tmux and Windows Terminal is terminal-dependent;
  the keyboard path is the guarantee, and a manual check on Jojo's
  Windows machine is part of acceptance for the clickable requirement.
- Very large files: rendering is bounded by visible rows; parse cost is
  rrg's existing cost and already measured acceptable.

## Size estimate

Roughly 600–900 lines including tests (estimate, not a commitment):
~150 view model, ~200 rendering, ~150 event handling, rest tests and
plumbing.

## Later steps (not this plan)

Step 1 candidate: section-scoped editing (double-click a section to edit
its lines in place, splice back by line range, re-parse). Step 2
candidate: alternate outline providers from the extraction modules
(Markdown headings, comment candidates) behind the same view model.
