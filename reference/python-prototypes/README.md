# flag-prototype — section extractors (Python, stdlib only)

Four standalone scripts that fold a file into its structural sections.
No dependencies — Python 3 only. Run from anywhere:

```
python3 <script>.py [path]
```

`path` is a file or a directory (recursive walk, skips hidden and build
dirs). No path = current directory. When nothing is found: a one-line
note on stderr, exit 0.

Directory walks skip test data by default — `testdata`, `testdb`,
`tests`, `test`, `fixtures`, `examples`, `__tests__`, `vendor`,
`third_party` directories, and test files (`test_*.py`, `*_test.go`,
`*.test.js`, `*.spec.ts`, ...). So a repo scan shows the real source
first instead of test fixtures and their nested copies. Use
`--include-tests` to scan them too. A file passed explicitly is always
scanned, even if it lives in a test directory.

## The four scripts

- **flag_scan.py** — defined flags per file: `flag (N) [L:start-end]` + names.
  PowerShell `param(...)`, Python argparse `add_argument` + click
  `@click.option`, Go `flag.*` (package calls and FlagSet methods, any
  variable name) plus hand-rolled Go `switch` cases with `"--flag"`
  labels, JS/TS commander/yargs `.option`, Rust clap builder `Arg::new`
  + derive `#[arg]` (one section per struct).
- **command_scan.py** — defined commands/subcommands: `command (N) [L:start-end]`
  + names. PowerShell `switch` cases, Python argparse `add_parser` + click,
  Rust clap (derive enum + builder), Go cobra `Use:`, JS/TS commander/yargs,
  shell `case` dispatch on the command argument.
- **md_fold.py** — Markdown sections: `section (N) [L:first-last]` + one
  `Title [L:start-end]` per top-level section (titles shown without the
  `#` markers). "Top level" = the shallowest header level with more than
  one header (a README with one H1 + ten H2s folds by H2).
  `--level N` (1-6) forces a level. `--tree` shows all header levels
  nested under their parent, 2 spaces of indentation per level
  (ignores `--level`). A file passed explicitly is read as Markdown
  whatever its extension.
- **comment_scan.py** — comment sections: `first-last | section (N)` +
  one `start-end | Title` per section (line range first). A section = a standalone comment
  block + the code up to the next such block. Comment blocks with no code
  between them merge into one section (title from the first block).
  **Line 1 always starts the first section**, so code before the first
  comment belongs to it. Titles are one sentence max, capped at 80
  characters with `...` when longer (cut at a word boundary).
  `--tree` nests sections by indentation; `--depth N` folds the tree at
  depth N (0 = roots only, implies `--tree`, folded nodes show
  `(+N hidden)`).

- **comment_pct.py** — comment percentage, via tokei: `comment_pct(path)`
  returns the fraction of lines that are comments, 0-1 (comments /
  (code + comments + blanks)). A small reusable helper kept separate
  so the main script can import it later. Run directly it prints the
  ratio to 3 decimals. Requires the `tokei` binary (on PATH, or in
  `~/.cargo/bin`).

- **defs_scan.py** — extract imports, classes, functions, variables
  and constants: per file, `imports(N):` / `classes(N):` /
  `functions(N):` / `variables(N):` / `constants(N):` with the names
  comma-separated by default. `--numbered` keeps the numbered-list
  view; `--json` prints a JSON array, one object per file (takes
  precedence over `--numbered`). `--no-imports`, `--no-classes`,
  `--no-functions`, `--no-variables`, `--no-constants` hide a part.
  The default scan is full (every level). `--depth N` limits it:
  0 = top level only, 1 = one level in, `all` = everything (the
  default). Depth is enclosing scopes for Python (ast) and brace
  depth for the regex languages; `--depth 0` is strictly top-level,
  so methods and class attributes (depth 1) need `--depth 1`.
  Python uses `ast` (exact, stdlib); Go, Rust, JS/TS,
  PowerShell use anchored regexes. Functions include nested ones
  and JS class methods (brace tracking inside class bodies).
  Imports: Python `import`/`from` (ast), Go `import` (single-line
  and block), Rust `use`, JS/TS `import`/`require`/`export from`,
  PowerShell `Import-Module`/`using module`/`#requires -Module`.
  Constants: Go `const`, Rust `const`/`static`, JS/TS `const`
  (non-function), Python UPPER_CASE names; PowerShell has no
  constant keyword, so all its assignments stay variables.
  Compare two or more files: `same <f1> <f2> [...]` lists what all
  of them share per part, `diff <f1> <f2> [...]` lists, per file,
  what is only in that file (in none of the others); both honour
  `--depth`, `--no-*`, `--numbered` and `--json`. JSON is
  `{"files": [...], "shared": {...}}` for same and
  `{"files": [...], "only_in": {<file>: {...}}}` for diff. Find
  where one definition lives afterwards: `locate <file> <name>`
  prints its line range, range-first (`10-15 | function
  Add-Bookmark`), followed by the source lines in that range,
  numbered, so no second fetch call is needed. Functions/classes
  get the full block range (ast `end_lineno` for Python,
  matching `}` for the brace languages; a bodyless declaration
  such as a trait method is one line), variables/constants/
  imports are one line; the range is expanded by `--context N`
  lines above and below (default 2, `--context 0` = exact),
  `--json` prints `{"file", "name", "kind", "start", "end",
  "lines": [...]}`. First definition wins when a name is defined
  more than once; an undefined name exits 1.

## Reference outputs (for pp.ps1)

- `pp-comment-sections.txt` — comment_scan flat output, 391 sections
- `pp-comment-tree.txt` — comment_scan `--tree` output, 10 roots, 391 sections

## Fixtures

`fixtures/` has one sample per detector/language (Go, JS, Python, Rust,
PowerShell, SQL, shell, Markdown, Ruby, Julia, Haskell, CSS, LaTeX,
MATLAB, Clojure). Run a script on a fixture to see the expected shape,
e.g. `python3 comment_scan.py fixtures/sample_comment_merge.py`.
