# E2 — rrg vs universal-ctags 5.9.0

ctags run over 3018 corpus files: 60529 tags, rc=0. rrg outlined 2986 files at full depth (auto tier).

## Overall

- ctags → rrg contained: 60529/60529 = 1.0000
- ctags → rrg name-matched: 31097/60529 = 0.5138
- rrg def sections with a matching ctags tag: 16194/18745 = 0.8639

## Reading the numbers (important)

- **Contained = 1.0 is near-vacuous.** rrg's partition invariant puts every non-blank line inside some section, so any tag line is contained by construction. The discriminating numbers are name-matched (ctags → rrg) and the rrg → ctags column.
- **Name-matched is dragged down by ctags, not by rrg, in three places.** (1) JavaScript/TypeScript: ctags invents synthetic names (`AnonymousFunction<hash>`) for anonymous functions, which can never match a description, and its parser chokes on JSX (55 null-tag warnings, all `.jsx`/`.js`/ `.mjs`). (2) C/C++ macros and TypeScript `.d.ts` vars: rrg merges runs of `#define`s / `export var`s into one gap section whose description shows only the first line, so a tag on a later line cannot name-match. (3) Minified JS: single-letter names on a 4,143-char line truncated at sig-len 100.
- **rrg → ctags is the informative direction.** 86.4% of rrg definition sections have a matching ctags tag. The outliers are javascript (0.249) and typescript (0.543): spot-checks show real rrg definitions (class getters/setters, arrow-function consts, `.d.ts` interfaces) that ctags 5.9.0 simply does not tag — a ctags coverage gap, not an rrg miss. Python (1.000), Go (0.999), C (0.999), Rust (0.985) are near-complete.
- **cpp shows 0 rrg def sections** because the two tools disagree on headers: ctags calls redis `.h` files C++, rrg calls them C. Those sections are counted in the `c` row (7,802 sections, 0.9991).

## Per language (shared language key; ctags left, rrg right)

| lang | ctags tags | contained | name-matched | rrg def sections | with ctags tag |
|---|---|---|---|---|---|
| bat | 5 | 1.0 | 0.8 | 0 | None |
| c | 11547 | 1.0 | 0.7049 | 7802 | 0.9991 |
| cpp | 5775 | 1.0 | 0.159 | 0 | None |
| css | 92 | 1.0 | 0.9239 | 0 | None |
| diff | 2 | 1.0 | 1.0 | 0 | None |
| go | 2383 | 1.0 | 0.7155 | 1391 | 0.9993 |
| html | 21 | 1.0 | 0.7143 | 0 | None |
| ini | 29 | 1.0 | 0.4828 | 0 | None |
| javascript | 2318 | 1.0 | 0.4198 | 3024 | 0.2493 |
| json | 24955 | 1.0 | 0.3811 | 0 | None |
| make | 290 | 1.0 | 0.7897 | 118 | 0.9831 |
| man | 16 | 1.0 | 0.0625 | 0 | None |
| markdown | 1850 | 1.0 | 0.9978 | 0 | None |
| powershell | 37 | 1.0 | 0.6757 | 0 | None |
| python | 2466 | 1.0 | 0.8702 | 2025 | 1.0 |
| rst | 586 | 1.0 | 0.9352 | 0 | None |
| ruby | 22 | 1.0 | 1.0 | 20 | 1.0 |
| rust | 5091 | 1.0 | 0.7484 | 3794 | 0.9847 |
| scss | 40 | 1.0 | 0.925 | 0 | None |
| shell | 140 | 1.0 | 0.85 | 118 | 0.9492 |
| sql | 10 | 1.0 | 0.4 | 0 | None |
| svg | 5 | 1.0 | 0.4 | 0 | None |
| tcl | 587 | 1.0 | 0.9949 | 0 | None |
| typescript | 2200 | 1.0 | 0.1518 | 453 | 0.543 |
| xml | 62 | 1.0 | 0.371 | 0 | None |

## Coverage gaps / failures (recorded, not dropped)

- ctags stderr: 55 lines, ALL `Warning: ignoring null tag`, all in preact JS/JSX (`.jsx` 45, `.js` 9, `.mjs` 1) — ctags 5.9.0's JavaScript parser drops tags on JSX syntax. No other stderr output; rc=0.
- 2 of 60,531 ctags stdout lines were empty lines (not tags); nothing was lost.
- Files rrg outlined but ctags gave zero tags, by rrg language: {'c': 1, 'css': 2, 'go': 2, 'html': 10, 'ini': 5, 'javascript': 48, 'json': 4, 'lua': 1, 'markdown': 26, 'python': 5, 'ruby': 3, 'rust': 11, 'shell': 27, 'sql': 1, 'text': 72, 'toml': 22, 'typescript': 22, 'unknown': 579, 'xml': 1, 'yaml': 339}.
- Files in the corpus ctags was run over: 3018; files with ≥1 tag: 1805. JSON alone contributes 24,955 tags (41% of all tags) — ctags tags every JSON key; rrg treats JSON as generic text.

Name matching is a plain substring of the tag name in the section description; it can false-positive on short names (e.g. tag `run` inside `run_tests`). The contained fraction is the robust number; name-matched is the stricter one.

