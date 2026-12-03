# Definition scanner — integration assessment

Architecture review of `defs_scan.py` (preserved in
`reference/python-prototypes/`). Per the assignment, the scanner is
**not** ported and no second general-purpose parser is built. This
document assesses which of its capabilities the corrected rrg
structural parser can eventually derive, and which would need
additional extraction logic.

## What defs_scan.py does

Three operations over five name categories (imports, classes,
functions, variables, constants):

1. **Scan** — per file, the defined names in each category, in
   source order, deduplicated. Default depth is *full*: nested and
   local definitions included (Go `:=`, Rust `let`, Python locals,
   JS class methods). `--depth N` limits by enclosing-scope depth.
2. **Compare** — `same` / `diff`: set intersection / symmetric
   difference of the name lists across two or more files.
3. **Locate** — for one name, its kind and full line range
   (functions/classes get their block range; variables, constants,
   and imports are one line), printed with the source lines and a
   configurable ±context expansion. First definition wins.

Implementation: Python via `ast` (exact); Go, Rust, JS/TS, and
PowerShell via anchored per-line regexes plus brace-depth tracking.
Its own header documents why: tree-sitter has no PowerShell grammar,
so regexes are the only single approach covering `pp.ps1`. It also
documents its regex weaknesses — a `func` inside a string or comment
can match, JS object-literal methods are missed, Go `var (...)`
blocks and Rust multi-line `use` are not expanded, brace counting
can be thrown off by braces in strings/comments.

## What rrg's parser already produces

At the baseline, every tier produces the same `model::Section` tree:
each section has a `kind` label (`fn`, `struct`, `class`, `imports`,
...), a `description` (the declaration line, whitespace-normalized),
a 1-based inclusive line range that includes decorators and the
closing delimiter, and `children` — a real hierarchy. Tree-sitter
grammars cover Python, Go, Rust, and JS/TS (four of defs_scan's five
languages); PowerShell is served by the profile tier, there being no
tree-sitter PowerShell grammar in rrg's pinned set either.

Two properties of the pipeline matter for derivation:

- **Post-processing mutates ranges.** Oversized leaves split into
  `part k/n` sections (default 150 lines) and tiny same-kind runs
  merge into `kind (N items)` groups. The *displayed* section range
  is therefore not always the *definition* range.
- **Sections have no name field.** A definition's name must be
  recovered from `description` (the declaration line) or added by
  Hana's corrected representation.

## Capability-by-capability verdict

| defs_scan capability | Derivable from the corrected parser? | Notes |
| --- | --- | --- |
| Classes / types, with ranges | **Yes** (tree-sitter languages) | Sections already carry kind + full range incl. decorators — strictly better than brace counting. Needs name extraction from the declaration line (or a name field in the corrected model). |
| Functions / methods, with ranges | **Yes** (tree-sitter languages) | Methods are children of class sections; the prototype's separate brace-tracked JS method pass is unnecessary under tree-sitter. |
| Qualified names | **Yes** | Ancestor walk over the section tree (`Class::method`, `module::Type::method` per language convention). defs_scan does not produce these at all — this is new value from the parser, not parity work. |
| Definition ranges for `locate` | **Yes, with one caveat** | Use the producer tree *before* split/merge post-processing, or carry a distinct definition range; a 200-line function is one definition but several display sections. |
| `locate` (name → first definition + source lines) | **Yes** for classes/functions | A name index over the section tree, first in source order. The ±context expansion is rendering, not extraction. |
| Imports | **Partially** | rrg already emits `imports` sections, but defs_scan lists individual module names while a section groups them (and tiny-run merging groups further). Enumerating names needs a small per-language pass over the section's own lines — narrow, but additional logic. |
| Top-level constants / variables | **Partially** | Top-level `const`/`static`/assignment sections exist, often merged into `consts (N items)` groups; names again need line-level enumeration inside the group, plus naming conventions (Python UPPER_CASE ⇒ constant is a rule over the variable list). |
| Local variables / constants (full-depth scan) | **No — additional extraction needed** | Locals live *inside* function sections; the Section tree does not itemize them. Deriving them means walking tree-sitter nodes within function bodies (assignment/`let`/`:=` targets) — a new extractor over the parse tree, not a read of the Section tree. For profile-tier languages (PowerShell) it means regexes like the prototype's. This is the single largest gap. |
| Depth limiting (`--depth N`) | **Mostly** | Section-tree depth approximates scope depth, but not exactly: synthetic gap sections, merges, and splits change tree depth without changing scope depth, and the prototype counts lambdas/comprehensions as Python scopes. A mapping must be defined (ideally against the pre-post-processing tree), or depth stays a defs-specific concept. |
| `same` / `diff` comparison | **Yes, trivially** | Pure set algebra over per-file name lists. It is a consumer of extraction output, not extraction; it needs nothing from the parser beyond the lists. |
| PowerShell definitions | **Profile tier only** | No tree-sitter grammar exists (the prototype's regexes exist for the same reason). rrg's PowerShell profile yields function/class sections; variables and module imports (`Import-Module`, `#requires`) would still need targeted extraction logic. |

## Recommendation

Do not port defs_scan. When the unified tool needs definition
summaries:

1. Derive classes, functions, methods, qualified names, and ranges
   from Hana's corrected structural representation — ideally with a
   real `name` field added there, and with definition identity kept
   distinct from post-processed display sections.
2. Add three small, separate extractors only where the parser
   genuinely cannot see: (a) import-name enumeration inside import
   sections, (b) local variable/constant extraction inside function
   bodies (tree-sitter node walk for grammar languages, regex for
   profile languages), (c) PowerShell variable/import details if the
   profile does not grow them.
3. Implement `same`/`diff` and `locate` as thin consumers over
   whatever name index results; neither justifies its own scanner.

## The 30-line compact view

The future compact view (file paths + classes + functions **longer
than 30 lines**, shorter ones optionally recoverable) is a
*rendering policy over ranges the parser already produces*:
`end - start + 1 > 30` on class/function sections, with the full
tree retained underneath so shorter definitions remain recoverable.
It must not become an extraction constraint — nothing in this
assessment, and nothing in Modules A–D, filters by definition size.
