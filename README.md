# rrg — folded, numbered code outlines for small language models

`rrg` prints a compact outline of source files — structure, comments, line
ranges — so a small language model (0.3B–2B) can navigate code it cannot
read whole. A second command fetches a section by number.

**Status: P1 complete.** Data model, generic (tier 3) fallback, language
detection, full `outline` + `get` CLI, and core tests are implemented.
`--tier treesitter|profile` fall back to generic with a notice until
P2/P3 land the tree-sitter mapping and TOML profiles. All tiers produce
the same section tree; ids are per-file pre-order, stable across depths.

## Build

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # required: non-login shells may not have cargo on PATH
cargo build --release
```

## Usage

```text
rrg [OPTIONS] <PATH>... [DEPTH]      # outline one or more files/dirs
rrg get [OPTIONS] <PATH> <ID>...     # fetch sections by id
```

### Outline

```sh
./target/release/rrg fixtures/rust/sample.rs
./target/release/rrg fixtures/python/sample.py 2     # depth via trailing arg
./target/release/rrg -d 2 fixtures/markdown/sample.md
./target/release/rrg src/                            # directory, recursive, gitignore-aware
./target/release/rrg a.py b.rs --json                # one JSON object per file
./target/release/rrg --stats a.py b.py               # coverage stats on stderr
./target/release/rrg --max-tokens 800 a.py           # auto-reduce depth to fit
./target/release/rrg --tier generic --lang rust a.txt
```

Output (one header line per file, then one line per section, 2-space
indent per level; `(+N)` = hidden descendants when folded):

```text
fixtures/rust/sample.rs  rust  40L  tier=generic  @32b3c7
[1] comment Sample Rust fixture for the P0 tree-sitter smoke test. L1-3
[2] code use std::collections::HashMap;       L5
[3] code pub struct Parser {                  L7-12 (+1)   // A tiny parser state holder.
```

Depth: `-d/--depth N` (default 1; 0 = file header only). The last
positional arg is treated as depth if it parses as an unsigned int and
does not exist as a path (`rrg file.rs 3`); an explicit `-d` always
wins, and a file literally named `3` stays a path.

Options: `--sig-len N` (default 100), `--comment-len N` (default 80)
— truncation in Unicode scalar values, `…` appended. `--max-tokens N`
reduces depth automatically and prints `# depth reduced 3 -> 1 to fit
800 tokens` first. `--max-file-bytes N` (default 2,000,000) skips
oversized files with a notice; `--max-section-lines N` (default 150)
splits oversized leaves into `part k/n`; `--merge-min N` (default 4)
merges runs of one-line same-kind sections.

### Get

```sh
./target/release/rrg get fixtures/python/sample.py 2
./target/release/rrg get fixtures/python/sample.py#2        # PATH#ID form
./target/release/rrg get --raw --context 2 file.py 2 4      # raw lines, context, several ids
./target/release/rrg get --hash 9f3a1c file.py 2             # warns if the file changed
```

Prints each requested section's lines (descendants included) with
line numbers (`  42 | code`), separated by `--- path#id L40-92 ---`
lines. Unknown id: `ERROR id 99 not found; valid ids: 1-37` on stderr,
exit 1 if any id fails.

## Test

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test        # 53 unit + 28 CLI integration tests (plain process spawning, no extra deps)
```

Unit tests cover: id stability across depths, range + partition
invariants, folding `(+N)` counts, `--max-tokens` depth reduction,
Unicode-safe truncation (CJK, emoji, combining marks), comment
attachment, license headers, heading detection (ATX/setext/`[section]`),
minified files, oversized splits, tiny merges, detection
(extension/filename/shebang/content sniff). Integration tests cover:
exit codes 0/1/2, multiple files, directories (sorted, gitignore),
unreadable files (dangling symlink — the suite runs as root, so
permission bits do not block reads), nonexistent paths, stdout vs
stderr separation, binary/oversized skips, `get` (exact range,
`--context`, multiple ids, unknown id, stale hash, `path#id`), and a
file literally named `3`.

Fixtures live under `fixtures/` for Rust, Python, Markdown, YAML,
TOML, JSON, plain text, and Makefile.

## Exit codes

0 success · 1 partial success (some files failed / some ids unknown) ·
2 usage error. Diagnostics, warnings, notices and `--stats` go to
stderr; outline and `get` output go to stdout. Binary files (NUL
bytes) and files over `--max-file-bytes` are skipped with a notice and
do not fail the run. A closed downstream pipe (`rrg … | head`) exits
quietly with 0 instead of panicking.

## Layout

```text
src/
  main.rs     entry point; dispatches to cli::run
  cli.rs      clap CLI shape, DEPTH-shorthand, outline/get execution, file walking
  model.rs    common section model + Stats
  rules.rs    shared rules: FNV-1a hash, normalization, truncation, comments,
              split/merge post-processing, partition verification, folding
  tier1.rs    tree-sitter tier — Rust grammar proof (P0) + mapping (P2)
  tier2.rs    TOML-profile tier (stub, P3)
  tier3.rs    generic fallback tier (indentation tree + paragraphs + headings)
  detect.rs   language detection (extension/filename/shebang/content sniff)
  output.rs   text/JSON rendering, depth folding, stats lines
tests/cli.rs  CLI integration tests (process spawning)
fixtures/     sample files per language (rust, python, markdown, yaml, toml, json, text, makefile)
DECISION.md   crate choices, versions, grammar strategy
ASSUMPTIONS.md  ambiguities resolved in P0/P1
```

## Robustness notes

- Never panics on input: each file's outlining is isolated with
  `catch_unwind`; invalid UTF-8 decodes lossily; CRLF, lone CR, BOM
  and mixed tabs/spaces are normalized; symlink loops cannot hang
  the walk (no symlink following + a visited-inode guard).
- Every non-empty text file produces at least one section. Lines
  longer than 2,000 chars make their paragraph one opaque `minified`
  section (threshold measured on the eval corpus: longest legitimate
  code line is 1,926 chars; minified lodash.js is 4,143).
- Content hash `@9f3a1c` is FNV-1a (first 6 hex chars) — deterministic
  across runs (std's `DefaultHasher` is randomly seeded and is never
  used for it).

## Hardware note

Built and tested on a 1.5-core shared cell with a 6 GiB memory cap
(`nproc` reports 4 shared CPUs), 138 GB disk free. Release build takes
~9 s on this cell. Outlining the whole eval corpus (2,794 files)
takes ~1.6 s; a single 8,829-line C file takes ~30 ms.
