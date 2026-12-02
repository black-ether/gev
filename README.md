# rrg — folded, numbered code outlines for small language models

`rrg` prints a compact outline of source files — structure, comments, line
ranges — so a small language model (0.3B–2B) can navigate code it cannot
read whole. A second command fetches a section by number.

**Status: P6 complete (final).** Tier 1 (tree-sitter) covers 21 languages (see
below) and Tier 2 (TOML profiles, `profiles/`) covers 19, of which 10
overlap with tier 1 and 9 have no grammar in this build. `--tier auto`
prefers tree-sitter, then profile, then generic; `--tier profile`
forces tier 2 (falling back to generic with a notice when no profile
exists for the language); `--tier treesitter` falls back to profile,
then generic. All tiers produce the same section tree; ids are
per-file pre-order, stable across depths. P4 made the generic tier
fully iterative (10,000-level indentation no longer overflows),
hardened every tier against panics on untrusted input (per-file
isolation, `ERROR path reason`, run continues), and added
property tests (`tests/property.rs`, proptest) plus a coverage-guided
fuzz target (`fuzz/`, cargo-fuzz on nightly). P5 evaluated the tool
end to end (E1–E7; see `results/` and `bench/bench-p5.md`). P6 fixed
the one real tier-1 error evaluation found (a Rust doc comment
orphaned by a `#[derive]` attribute) and wrote the final report
(`REPORT.md`). Benchmarks live in
`bench/` with results in `results/` (see `bench/bench-p5.md` and
`results/benchmark.csv`).

## Tier 1 languages (tree-sitter)

rust, python, javascript, typescript (also `.tsx`), go, c, cpp, java,
csharp, ruby, php, swift, scala, haskell, lua, r, shell (bash),
zig, dart, elixir, erlang — 21 grammars, all pinned exactly (versions
in `DECISION.md`). Dropped per the 15-minute rule (core never
downgraded): clojure, kotlin, perl — those now have Tier 2 profiles.
Languages with no grammar at all (markdown, yaml, toml, json, text,
…) always use generic.

## Tier 2 languages (TOML profiles)

rust, python, javascript, typescript, go, c, cpp, java, ruby, shell
(also have tier-1 grammars — used for the tier 2 vs tier 1
comparison), plus perl, kotlin, clojure, julia, make, dockerfile,
hcl/terraform, protobuf (no grammar in this build). The profile
format is documented in `profiles/README.md` with a complete worked
example. Profiles are embedded in the binary; `--profile-dir DIR`
loads extra profiles, and `~/.config/rrg/profiles/` is loaded too
(silently skipped if absent). Later sources override earlier ones by
profile `id`; a malformed profile is reported on stderr and skipped.
Markdown deliberately has no profile: the profile tier only fills
top-level gaps, so prose between headings would vanish (generic keeps
it as text/code leaves).

## Build

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # required: non-login shells may not have cargo on PATH
cargo build --release
```

## Usage

```text
rrg [OPTIONS] <PATH>... [DEPTH]      # outline one or more files/dirs
rrg get [OPTIONS] <PATH> <ID>...     # fetch sections by id
rrg line [OPTIONS] <SPEC> <PATH>     # show exact lines with context
rrg find [OPTIONS] <PATTERN> <PATH>  # search for a regex with context
```

### Outline

```sh
./target/release/rrg fixtures/rust/sample.rs
./target/release/rrg fixtures/python/sample.py 2     # depth via trailing arg
./target/release/rrg -d 2 fixtures/markdown/sample.md
./target/release/rrg src/                            # directory, recursive, gitignore-aware
./target/release/rrg a.py b.rs --json                # one JSON object per file
./target/release/rrg --tree fixtures/powershell/sample.ps1   # tree view, no [N] ids
./target/release/rrg --standalone-comments fixtures/rust/sample.rs  # comments as sections, not annotations
./target/release/rrg --stats a.py b.py               # coverage stats on stderr
./target/release/rrg --max-tokens 800 a.py           # auto-reduce depth to fit
./target/release/rrg --tier generic --lang rust a.txt
./target/release/rrg --tier profile fixtures/perl/sample.pl
./target/release/rrg --profile-dir ~/my-profiles fixtures/foo.klingon
```

Output (one header line per file, then one line per section, 2-space
indent per level; `(+N)` = hidden descendants when folded):

```text
fixtures/rust/sample.rs  rust  59L  tier=treesitter  @62d350
[1] comment // Sample Rust fixture for the P0 tree-sitter smoke test. L1-3
[2] imports use std::collections::HashMap;    L5
[3] struct pub struct Parser {                L7-12   // A tiny parser state holder.
```

Depth: `-d/--depth N` (default 1; 0 = file header only). The last
positional arg is treated as depth if it parses as an unsigned int and
does not exist as a path (`rrg file.rs 3`); an explicit `-d` always
wins, and a file literally named `3` stays a path.

`--tree` renders the same outline as a tree view with no `[N]` ids —
the ID-free reading view. The default numbered format keeps its ids,
and `rrg get` still addresses sections by id. `--json` wins over
`--tree` when both are given. The tree groups a file by its author
markers (`#region …` / `#T<digits>|…`), titles it from the leading
comment block, and expands short statement runs into one detail line
per statement (`$x → <rhs>`, commands with flags, condition
paraphrases); see `results/powershell-root-outline-experiment.md`
("Tree output mode") for the derivation rules and the pp.ps1 diff.

`--standalone-comments` shows comments as their own `comment`
sections instead of attaching them to the following declaration as a
trailing `// …` annotation. A comment is either a section or an
annotation, never both: with the flag on, the items below lose their
annotations and the comment lines become sections of their own
(`[3] comment /// Tier selection for section extraction. L36`,
`[4] enum TierOpt { L37-43`). Comments that already become sections
(file headers, blank-line-separated separators) are unaffected. The
flag applies to the tree-sitter and profile tiers and to `--tree`
mode, which renders from the same section tree; the generic fallback
tier does not implement it (its leading-comment annotation is
intra-section — splitting it out would need re-splitting sections in
`finalize`), and its comment leaves keep merging as before. With the
flag off (the default) output is byte-identical to before the flag
existed. One consequence to be aware of: consecutive one-line
`comment` leaves normally merge into `comment (N items)`; with the
flag on they stay separate, so a file with many lone comments grows
more top-level sections (e.g. `src/cli.rs` 30 → 48 sections,
`pp.ps1` 27 → 36).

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
./target/release/rrg get --hash fa68f6 fixtures/python/sample.py 2   # warns if the file changed
```

Prints each requested section's lines (descendants included) with
line numbers (`  42 | code`), separated by `--- path#id L40-92 ---`
lines. Unknown id: `ERROR id 99 not found; valid ids: 1-37` on stderr,
exit 1 if any id fails.

### Line and find

```sh
./target/release/rrg line 19 fixtures/python/sample.py
./target/release/rrg line 23,67 file.rs                # several lines, highlighted in place
./target/release/rrg line 10-32 file.rs                # exact range
./target/release/rrg line 3,10-12 --context 0 file.rs  # no context lines
./target/release/rrg find 'def \w+' src/              # regex, recursive, gitignore-aware
./target/release/rrg find -F 'a.b' file.rs             # literal match, not a regex
```

`line` takes a spec — a single number, a range `A-B`, or
comma-separated items (`3,10-12`) — and one file. It prints the
file's outline (depth from `-d`, default 1) with the requested
lines inlined as code directly under their section, so a line or
range is highlighted without leaving the outline view. The
requested lines are marked `>` and the context lines `|`, the
same `N > code` / `N | code` style as `get`, indented one level
under their section; the rest of the outline is unchanged. Code
lines are interleaved with child sections in source order, so a
range spanning a section boundary still reads top to bottom.
The inlined code is the verbatim source — comments included —
whatever `--no-comments` does to the outline. Two lines of
context print on each side by default, and overlapping or
adjacent windows merge, so a line is never printed twice:

```text
fixtures/python/sample.py  python  63L  tier=treesitter  @fa68f6
L16-30 | class Parser: (+2)   // A tiny parser state holder.
  17 |     """A tiny parser state holder."""
  18 |
  19 >     def __init__(self, src):
  20 |         # Source text being parsed.
  21 |         self.src = src
L33-40 | fn main():   // Entry point: parse stdin and print tokens.
...
```

A target past the end of the file is an error
(`ERROR line 99 out of range; file has 9 lines`, exit 1); a range
whose start is in range but whose end runs past the end is clamped
with a warning on stderr instead of failing. `0`, a reversed
range, and non-numeric input are spec errors (exit 1).

`find` takes a regex and a file or a directory (recursive,
respecting `.gitignore`, sorted — the same walk as the outline
command) and prints one block per match window, grouped by file
with a file header per block. The shown lines are printed the
way `get` does (`  42 | code`), with the matching lines marked
`>` instead of `|`, and two lines of context on each side by
default:

```text
--- fixtures/python/sample.py L19 ---
17 |     """A tiny parser state holder."""
18 |
19 >     def __init__(self, src):
20 |         # Source text being parsed.
21 |         self.src = src
```

`-F/--fixed-strings` matches the pattern literally. An invalid
regex is a usage error (exit 2). No matches prints
`rrg: no matches for '<pattern>' in <path>` on stdout and exits 1
(grep convention). Binary files are skipped with a notice, as
elsewhere.

Context is configurable: `--context N` on either subcommand
wins, then the config file, then the default of 2. The config
file is `~/.config/rrg/config.toml` (`$RRG_CONFIG` overrides the
path, which is how tests point at a temp file):

```toml
line_context = 1
find_context = 0
```

The two commands have separate keys on purpose: the context you
want around an exact line is not necessarily the context you
want around a search hit. A missing config file is fine
(defaults apply); an unreadable or invalid one warns on stderr
and defaults apply. Both commands reuse the outline command's
file loading: files over `--max-file-bytes` (default 2 MB) and
files containing NUL bytes are skipped with a notice.

## Test

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test        # 140 tests: 97 unit + 38 CLI integration + 4 proptest
                  # property tests (1,000 + 256 + 256 + 256 cases) + 1 snapshot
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
file literally named `3`. Tier-1 tests cover: one smoke test per
grammar (root kind, zero/few ERROR nodes, expected named nodes), the
generic selection policy, comment attachment exceptions (Python
docstrings, Rust `//!`, JSDoc/Javadoc), health-check fallback
(partially and mostly broken files), parse timeout on a pathological
input, 10,000-level nesting without stack overflow, partition/range
invariants on tier-1 output, and id stability at depths 1/2/3.
Tier-2 tests cover: profile loading (embedded 19, malformed rejected,
directory override, missing dir silent, path matching), the
lexer-aware matcher (braces in strings/comments, raw and template
strings, heredocs, continuation lines, end-keyword blocks, Ruby
modifier `if` and endless methods, tags and headings styles),
per-profile fixtures for all 19 profiles, tier selection
(`--tier profile`, auto precedence, health-check fallback to tier 2),
`--profile-dir` and `~/.config/rrg/profiles/` loading via the CLI.
Golden snapshots (`tests/snapshots.rs`) compare the binary's
`-d 3` output on 19 fixtures against committed
`fixtures/<lang>/expected.txt` files (plain expected files, not
`insta` — see ASSUMPTIONS.md).

Fixtures live under `fixtures/` for all 21 tier-1 languages plus
Markdown, YAML, TOML, JSON, plain text, Makefile, and the 7 new
tier-2-only languages (perl, kotlin, clojure, julia, dockerfile,
hcl, protobuf).

## Benchmarks and fuzzing (P4–P5; final numbers in REPORT.md §5)

```sh
python3 bench/measure.py     # hyperfine-based: cold start, 100k LOC dir
                             # per tier + thread scaling, RSS, `get` latency
cargo +nightly fuzz run outline -- -max_total_time=120 -max_len=4096
```

Results land in `results/bench-*.csv` (+ `bench/bench-p4.md` summary).
Hardware: 1.5-core shared cell, 6 GiB cap, `nproc` reports 4 shared
CPUs, no GPU — the 20 ms cold-start target is judged on that box,
with the spread reported, not hidden. See `fuzz/README.md` for the
fuzz setup (nightly 1.102.0, cargo-fuzz).

## Exit codes

0 success · 1 partial success (some files failed / some ids unknown) ·
2 usage error. Diagnostics, warnings, notices and `--stats` go to
stderr; outline and `get` output go to stdout. Binary files (NUL
bytes) and files over `--max-file-bytes` are skipped with a notice and
do not fail the run. A closed downstream pipe (`rrg … | head`) exits
quietly with 0 instead of panicking. `line` exits 1 on a bad spec or
an out-of-range line; `find` exits 1 when nothing matches (grep
convention) and 2 on an invalid regex; the `no matches` message goes
to stdout.

## Layout

```text
src/
  main.rs     entry point; dispatches to cli::run
  cli.rs      clap CLI shape, DEPTH-shorthand, outline/get execution, file walking
  model.rs    common section model + Stats
  rules.rs    shared rules: FNV-1a hash, normalization, truncation, comments,
              split/merge post-processing, partition verification, folding
  tier1.rs    tree-sitter tier — Rust grammar proof (P0) + mapping (P2)
  overrides.toml  data-driven per-language overrides for tier 1
              (name/body fields, extra section rules), embedded
  tier2.rs    TOML-profile tier (P3): profiles, lexer-aware matcher
  tier3.rs    generic fallback tier (indentation tree + paragraphs + headings)
  detect.rs   language detection (extension/filename/shebang/content sniff)
  output.rs   text/JSON rendering, depth folding, stats lines
  tree.rs     `--tree` rendering: ID-free tree view (groups from author
              markers, statement summaries); default format untouched
  timing.rs   manual timing spans (RRG_TIMING=1); samply/perf unavailable here
tests/cli.rs  CLI integration tests (process spawning)
tests/snapshots.rs  golden snapshot tests (19 languages, expected files)
fixtures/     sample files per language (35 dirs: 21 tier-1 grammars
              + markdown, yaml, toml, json, text, makefile, and the 8
              tier-2-only languages); snapshots cover 19 of them via
              fixtures/<lang>/expected.txt
profiles/     tier-2 TOML profiles (19), embedded at build time;
              profiles/README.md documents the format
DECISION.md   crate choices, versions, grammar strategy
ASSUMPTIONS.md  ambiguities resolved in P0/P1/P3
```

## Robustness notes

- Never panics on input: each file's outlining is isolated with
  `catch_unwind` — per tier call, plus an outer net around the whole
  per-file outline in P4 — and a failing file reports
  `ERROR path reason` while the run continues (exit 1). Invalid UTF-8
  decodes lossily; CRLF, lone CR, BOM and mixed tabs/spaces are
  normalized; symlink loops cannot hang the walk (no symlink following
  + a visited-inode guard).
- Deep nesting cannot overflow the stack: tier 1, tier 3
  (`build_indent`/`finalize_list`, iterative since P4), the
  post-processing, verification, id assignment, JSON rendering and
  text rendering are all iterative; a 10,000-level file outlines
  cleanly through every tier. Heading nesting is bounded by levels
  1–6 and `wrapper_child` by depth 16 (see ASSUMPTIONS.md 55).
- Every non-empty text file produces at least one section. Lines
  longer than 2,000 chars make their paragraph one opaque `minified`
  section (threshold measured on the eval corpus: longest legitimate
  code line is 1,926 chars; minified lodash.js is 4,143).
- Content hash `@9f3a1c` is FNV-1a (first 6 hex chars) — deterministic
  across runs (std's `DefaultHasher` is randomly seeded and is never
  used for it).

## Hardware note

Built and tested on a 1.5-core shared cell with a 6 GiB memory cap
(`nproc` reports 4 shared CPUs), 138 GB disk free. A clean release
build takes ~2m 15s on this cell (measured P6, clean checkout);
an incremental rebuild after a small change takes ~18 s. Outlining
the whole eval corpus (2,794 files) takes ~6 s (5.7–7.0 s over
three runs, P6); a single 8,829-line C file takes ~100 ms.
