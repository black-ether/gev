# Python-to-Rust compatibility report

Method: for every module, the Rust extractor and the preserved
Python prototype were run on **identical inputs** (the supplied
fixtures, byte-identical copies under `fixtures/extraction/`, plus
authored edge fixtures and one real-world file), and their
structured results were compared field-by-field or name-for-name.
Every difference found is listed below and classified as exactly one
of: **intended compatibility** (same behaviour, possibly reached
differently), **corrected prototype defect**, **deliberate
architectural improvement**, **regression**, or **unsupported
behavior**. There are **no open regressions**.

## Module A — Markdown (`md_fold.py`)

8 files, 22 comparisons (headings, levels, ranges, tree shape,
suggested level): **0 differences.** The Rust module additionally
detects Setext headings, which the prototype's fixture set does not
exercise; behaviour on the supplied corpus is identical.

## Module B — Comments (`comment_scan.py`)

16 supplied fixtures: **12 identical; 4 differ**, every difference
attributable to two corrections:

| Fixture | Difference | Classification |
| --- | --- | --- |
| sample_comment.py, sample_leading_code.py, sample_indented_first.py | First candidate starts at its own comment instead of line 1; the preceding code is reported separately as unassociated | **corrected prototype defect** |
| sample_comment_tree.py | "Parse the contents." candidate's associated range is 8–9 instead of the prototype's 8–10: association stops at a dedent below the candidate's indent, so the dedented `return data` is not claimed | **corrected prototype defect** |

Real-world check, the current `pp.ps1` (2,565 lines): prototype 421
sections, Rust 421 candidates, 387 position-identical; the 34
differing pairs are the same candidates with different end lines —
the dedent-stop correction (e.g. 77–83 → 77–79) plus one boundary
nuance at the file header (prototype 1–17 vs Rust 1–18, the header
grouping extending one line further). Rust found 459 blocks / 856
fragments on the file. Classifications: corrected prototype defect
(the end-line differences), intended compatibility (the count and
identity agreement).

The Rust lexer also handles constructs the prototype's fixture set
does not cover — comment markers inside strings, template literals
with `${}` nesting, raw strings, heredocs, and here-strings are not
comments (authored fixtures: strings-and-literals.py, heredoc.sh,
template.js). No prototype behaviour was contradicted on any input
where the prototype produces a defined result.

## Module C — Statistics (`comment_pct.py`)

`comment_pct.py` shells out to the `tokei` binary, which is **not
installed in this environment**, so the prototype returns `None`
here and no live run comparison is possible. Module C instead
matches the prototype's documented convention exactly:
`comments / (code + comments + blanks)`, with mixed (code + comment)
lines counted as code — the same whole-line convention tokei uses.
Hand-counted expectations on the supplied Python fixture are
asserted in tests (24 lines = 5 code + 1 mixed + 11 comment +
7 blank; percentage 11/24). Classification: intended compatibility
(by convention, verified by hand count; a live tokei comparison is
**unsupported behavior** in this environment, not a difference).

## Module D — CLI structure (`flag_scan.py` + `command_scan.py`)

12 supplied fixtures compared name-for-name across both prototypes'
section outputs: **9 exact; 3 difference groups**, all classified:

| Fixture | Difference | Classification |
| --- | --- | --- |
| sample_click.py, sample.js | The prototypes emit `-v` and `--verbose` (resp. `-d` / `--debug`) as separate tokens; the Rust model emits one flag record carrying both the short alias and the long name | **deliberate architectural improvement** |
| sample_handrolled.go | Rust additionally reports the plain-word case labels `go` and `show` as dispatch commands. `flag_scan.py` explicitly defers plain words to the command side ("subcommands left for command_scan"), but `command_scan.py` has no Go hand-rolled detector, so the two prototypes together drop them; the combined module honours the stated deferral | **intended compatibility** |

Beyond the name sets, the Rust module records information the
prototypes compute but do not surface (types and defaults on
declaration lines, click/argparse command-to-flag association,
shell `name|alias` alternatives, observed-vs-heuristic evidence).
These are additive: no prototype name, range, or grouping was
changed by them.

## Before-and-after examples

Markdown, `fixtures/extraction/markdown/readme-single-h1.md`
(one H1, three H2s):

```
Prototype (md_fold, default view)     Rust (extract_markdown)
# Guide            [1-9]              headings: 4 (complete hierarchy kept)
  ## Install       [3-4]              suggested_initial_level: 2
  ## Usage         [5-6]              selected view at level 2:
  ## API           [7-9]                Install [3-4], Usage [5-6], API [7-9]
```
Same headings, same ranges; the difference is representational —
the Rust result keeps the H1 in the hierarchy and treats the level
choice as a view.

Comments, prototype defect correction
(`fixtures/extraction/comments/supplied-sample_leading_code.py`):

```
x = compute()          <- line 1-2: code before the first comment
y = compute2()
# Section title        <- line 3
z = run()
```
Prototype: the first section starts at line 1, claiming the two
leading code lines. Rust: the candidate starts at line 3; lines 1–2
are reported as `leading_code_range` / unassociated code.

CLI, merged short/long (`sample_click.py` line 7):

```
Prototype tokens:  -v   --verbose     (two section entries)
Rust:              one CliFlag { long: "verbose", short: "v",
                   display: "--verbose", framework: "click",
                   evidence: observed, command: Some(0) }
```

## Summary

| Module | Compared | Identical | Differences | Regressions |
| --- | --- | --- | --- | --- |
| A Markdown | 8 files / 22 checks | 22 | 0 | 0 |
| B Comments | 16 fixtures + pp.ps1 | 12 fixtures; 387/421 positions on pp.ps1 | 4 fixtures + 34 pp.ps1 pairs — all the two corrections | 0 |
| C Statistics | convention + hand counts | matches | 0 (live tokei run unsupported here) | 0 |
| D CLI | 12 fixtures | 9 | 3 groups (1 improvement, 1 intended compatibility) | 0 |
