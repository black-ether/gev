# rrg — technical reference

Reference for `rrg` and its viewer, `gev-editor`. See the
[README](../README.md) for an introduction and everyday commands.

## Language tiers and selection

Tier 1 (tree-sitter) covers 24 language ids (see below) and Tier 2
(TOML profiles, `profiles/`) covers 19, of which 10 overlap with
tier 1 and 9 have no grammar in this build. `--tier auto` prefers
tree-sitter, then profile, then generic; `--tier profile` forces
tier 2 (falling back to generic with a notice when no profile
exists for the language); `--tier treesitter` falls back to profile,
then generic. All tiers produce the same section tree.

### Tier 1 languages (tree-sitter)

rust, python, javascript, typescript, tsx, go, c, cpp, css, java,
csharp, ruby, php, swift, scala, haskell, lua, r, shell (bash),
zig, dart, elixir, erlang, html — 24 language ids over 23 grammar
crates, all pinned exactly (see the historical [crate choices and versions][crate-choices-and-versions]).
Dropped per the 15-minute rule (core never downgraded): clojure, kotlin, perl —
those now have Tier 2 profiles. Languages with no grammar at all
(markdown, yaml, toml, json, text, …) always use generic.

### Tier 2 languages (TOML profiles)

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

## Usage

```text
rrg [OPTIONS] <PATH>... [DEPTH]      # outline one or more files/dirs
rrg line [OPTIONS] <SPEC> <PATH>     # show exact lines, inlined in the outline
rrg find [OPTIONS] <PATTERN> <PATH>  # search for a regex
```

### Outline

```sh
./target/release/rrg fixtures/rust/sample.rs
./target/release/rrg fixtures/python/sample.py 2     # depth via trailing arg
./target/release/rrg -d 2 fixtures/markdown/sample.md
./target/release/rrg src/                            # directory, recursive, gitignore-aware
./target/release/rrg a.py b.rs --json                # one JSON object per file
./target/release/rrg --tree fixtures/powershell/sample.ps1   # tree view
./target/release/rrg --show-comments --standalone-comments fixtures/rust/sample.rs  # comments as sections, not annotations
./target/release/rrg --stats a.py b.py               # coverage stats on stderr
./target/release/rrg --max-tokens 800 a.py           # auto-reduce depth to fit
./target/release/rrg --tier generic --lang rust a.txt
./target/release/rrg --tier profile fixtures/perl/sample.pl
./target/release/rrg --profile-dir ~/my-profiles fixtures/foo.klingon
```

Output (one header line per file, then one line per section, 2-space
indent per level):

```text
fixtures/rust/sample.rs
L1-5   | use std::collections::HashMap;
L6-12  | pub struct Parser {
L13-31 | impl Parser {
```

Depth: `-d/--depth N` (default 1; 0 = file header only). The last
positional arg is treated as depth if it parses as an unsigned int and
does not exist as a path (`rrg file.rs 3`); an explicit `-d` always
wins, and a file literally named `3` stays a path.

`--tree` renders the same outline as a tree view.
`--json` wins over `--tree` when both are given. The tree groups a file by its author
markers (`#region …` / `#T<digits>|…`), titles it from the leading
comment block, and expands short statement runs into one detail line
per statement (`$x → <rhs>`, commands with flags, condition
paraphrases); see the
[historical PowerShell outline experiment][historical-powershell-outline-experiment]
("Tree output mode") for the derivation rules and the pp.ps1 diff.

`--show-comments` restores comments in the outline: items carry
their trailing `// …` annotation again and unattached comment blocks
become `comment` sections. By default comments are dropped entirely,
so the outline shows code structure only.

`--standalone-comments` shows comments as their own `comment`
sections instead of attaching them to the following declaration as a
trailing `// …` annotation. It only has an effect together with
`--show-comments` — with comments dropped (the default) there is
nothing to make standalone. A comment is either a section or an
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

### Line and find

```sh
./target/release/rrg line 19 fixtures/python/sample.py
./target/release/rrg line 23,67 file.rs                # several lines, highlighted in place
./target/release/rrg line 10-32 file.rs                # exact range
./target/release/rrg line 3,10-12 file.rs              # several lines, highlighted in place
./target/release/rrg find 'def \w+' src/              # regex, recursive, gitignore-aware
./target/release/rrg find -F 'a.b' file.rs             # literal match, not a regex
```

`line` takes a spec — a single number, a range `A-B`, or
comma-separated items (`3,10-12`) — and one file. It prints the
file's outline (depth from `-d`, default 1) with the requested
lines inlined as code directly under their section, so a line or
range is highlighted without leaving the outline view. The
requested lines are marked `>` and the context lines `|`,
indented one level under their section; the rest of the outline
is unchanged. Code lines are interleaved with child sections in
source order, so a range spanning a section boundary still reads
top to bottom.
The inlined code is the verbatim source — comments included —
whatever `--show-comments` does to the outline. Exactly the
requested lines print — no context lines — and consecutive
requested lines merge into one block:

```text
order_service.py
L1     | """Order processing module.
L3-4   | File-level doc comment: the outline should surface this at depth 0.
L6     | from dataclasses import dataclass
L8     | MAX_RETRIES = 3 # top-level constant
L11-22 | class Item: # [L1] class
    15 >       id: int
L23-31 | class Order: # [L1] class
...
```

A target past the end of the file is an error
(`ERROR line 99 out of range; file has 9 lines`, exit 1); a range
whose start is in range but whose end runs past the end is clamped
with a warning on stderr instead of failing. `0`, a reversed
range, and non-numeric input are spec errors (exit 1).

`find` takes a regex and a file or a directory (recursive,
respecting `.gitignore`, sorted — the same walk as the outline
command). It prints each file that has a match as its outline
(depth from `-d`, default 1), with the matching lines inlined as
code directly under their section, marked `>` — the same
presentation as `line`, so each hit shows in its structural
context (rg already does the bare grep form). The inlined code
is the verbatim source — comments included — whatever
`--show-comments` does to the outline. `--tree` renders the
matches as detail lines under their section:

```text
order_service.go
L1-4   | package main
L6     | import "fmt"
L8-9   | const MaxRetries = 3
     8 >   // MaxRetries is a top-level constant.
     9 >   const MaxRetries = 3
L11-17 | type Item struct { // [L1] type
...
```

`-F/--fixed-strings` matches the pattern literally. `-c/--context N`
(find-only) shows N lines around each match, marked `|` (matches are
`>`). An invalid regex is a usage error (exit 2). No matches prints
`rrg: no matches for '<pattern>' in <path>` on stdout and exits 1
(grep convention). Binary files are skipped with a notice, as
elsewhere. Both commands reuse the outline command's
file loading: files over `--max-file-bytes` (default 2 MB) and
files containing NUL bytes are skipped with a notice.

## Exit codes

0 success · 1 partial success (some files failed) ·
2 usage error. Diagnostics, warnings, notices and `--stats` go to
stderr; outline output goes to stdout. Binary files (NUL
bytes) and files over `--max-file-bytes` are skipped with a notice and
do not fail the run. A closed downstream pipe (`rrg … | head`) exits
quietly with 0 instead of panicking. `line` exits 1 on a bad spec or
an out-of-range line; `find` exits 1 when nothing matches (grep
convention) and 2 on an invalid regex; the `no matches` message goes
to stdout.

## Tests

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --all   # 185 lib + 46 CLI + 4 property + 2 snapshot
                   # (proptest: 1,000 + 256 + 256 + 256 cases)
```

CI (`.github/workflows/test.yml`) runs `cargo test --all` on
`ubuntu-latest` and `windows-latest` on every push and pull request.

Unit tests cover: id stability across depths, range + partition
invariants, folding `(+N)` counts, `--max-tokens` depth reduction,
Unicode-safe truncation (CJK, emoji, combining marks), comment
attachment, license headers, heading detection (ATX/setext/`[section]`),
minified files, oversized splits, tiny merges, detection
(extension/filename/shebang/content sniff). Integration tests cover:
exit codes 0/1/2, multiple files, directories (sorted, gitignore),
unreadable files (dangling symlink — the suite runs as root, so
permission bits do not block reads), nonexistent paths, stdout vs
stderr separation, binary/oversized skips, and a
file literally named `3`. Tier-1 tests cover: one smoke test per
grammar (root kind, zero/few ERROR nodes, expected named nodes), the
generic selection policy, comment attachment exceptions (Python
docstrings, Rust `//!`, JSDoc/Javadoc), health-check fallback
(partially and mostly broken files), parse timeout on a pathological
input, 10,000-level nesting without stack overflow (including the
drop, on a 1 MiB thread), and partition/range
invariants on tier-1 output.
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
`insta` — see the [early development notes][early-development-notes]).

Fixtures live under `fixtures/` (38 directories): all 24 tier-1
language ids, the 9 tier-2-only languages (perl, kotlin, clojure,
julia, makefile, dockerfile, hcl, powershell, protobuf), plus
Markdown, YAML, TOML, JSON and plain text.

## Fuzzing and historical benchmarks

```sh
cargo +nightly fuzz run outline -- -max_total_time=120 -max_len=4096
```

The historical [benchmark script][benchmark-script]
used Hyperfine to measure cold start, 100k-LOC directory scans by tier,
thread scaling and RSS. It wrote `results/bench-*.csv`; see the
[P4 benchmark summary][p4-benchmark-summary].
Hardware: 1.5-core shared cell, 6 GiB cap, `nproc` reports 4 shared
CPUs, no GPU — the 20 ms cold-start target is judged on that box,
with the spread reported, not hidden. See `fuzz/README.md` for the
fuzz setup (nightly 1.102.0, cargo-fuzz). Final evaluation numbers
are in [section 5 of the historical final report][section-5-of-the-historical-final-report].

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
fixtures/     sample files per language (38 dirs: the 24 tier-1
              language ids, the 9 tier-2-only languages, and
              markdown, yaml, toml, json, text)
profiles/     tier-2 TOML profiles (19), embedded at build time;
              profiles/README.md documents the format
```

`gev-editor` lives in `tui/` as its own crate (`gev`), depending on
the library above; see the
[theme reference](tui/THEME.md).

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
  text rendering are all iterative, and destruction is too — a manual
  `Drop` drains a section's children onto a heap stack (the derived
  recursive destructor overflowed a 1 MiB thread on Windows at
  destruction time, after every other stage had completed; fixed
  2026-12-03, see the [early development notes][early-development-notes-124]).
  A 10,000-level file outlines cleanly through every tier. Heading nesting is bounded by levels
  1–6 and `wrapper_child` by depth 16 (see the [early development notes][early-development-notes-55]).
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

## gev-editor — the viewer

Run `gev-editor --help` for the full key reference.

View-mode keys: arrows move and fold, Enter edits the
section in place (Ctrl+S saves, byte-preserving outside the
section), `c` toggles compact mode, `t` cycles theme presets,
`m` switches to the comments view, `/` (or Ctrl+F) opens find,
`q` quits.

Find is a plain substring search with smart case (an
all-lowercase query matches case-insensitively; any uppercase
letter makes it case-sensitive). In view mode it spans the whole
file: every match on a rendered row is highlighted (the
`[ui] search_match` / `search_current` theme entries), a folded
section tallies the matches it hides on its header row, and
jumping to a match expands its ancestor sections and the
containing section — a match on a root gap line renders despite
compact mode while it is current. Esc closes the search bar and
keeps the search (`n`/`N` cycle, announcing `find: k/N`); the
bar's ✕ button closes and clears it. In edit mode (Ctrl+F) the
scope is the section buffer only: cycling moves the cursor onto
each match and selects it, so typing replaces it, and buffer
edits recompute the matches on the live-highlight debounce.
Search state is per-session; it is never written to
`state.toml`.

The comments view shows the file's logical structure instead of
its physical one: comment section candidates extracted by the
library's comment module (`src/extract/`), gated by its
statistics — a language with no comment profile, or a file with
fewer than three comment sections, gets a notice instead of a
view (pressing `m` again forces it). Sections are nested by a
combined rule: the physical section containing a comment is the
primary key, indentation decides within one container (a
one-column difference is alignment noise, not a level), and
numbered title labels (`1.`, `1.2`, …) override indentation.
The view is read-only; editing stays in the structure view.

Configuration lives in `~/.config/gev/`: `theme.toml` (themes,
footer hints, presets) and `state.toml` (the viewer's remembered
preset, compact and comments-view choices). Both are documented
in `docs/tui/THEME.md`.

The ask panel (`a` in view mode) talks to an OpenAI-shaped
chat-completions endpoint (OpenRouter by default) through
`ureq` + rustls, streaming on a background thread into a
bottom conversation panel. The provider config is
`~/.config/gev/ai.toml`: a `[[providers]]` list (`name`,
`base_url`, `api_key_env`, `model`) plus
`system_prompt_extra` — the Phase-1 flat fields still
parse as a single provider. Ctrl+P in the panel switches
provider and model (the model list is fetched live from
`GET /models`); choices persist as overrides in
`state.toml`, never by rewriting `ai.toml`. For an environment-backed provider,
the key is read from the named variable at send time. The
first message carries the folded outline with the cursor's
section marked, a `Target:` breadcrumb line, and that
section's source; a plain-text NEED protocol
(`NEED: lines <a>-<b>` / `section "<path>"` / `find "<term>"`,
at most four rounds per question) lets the model fetch more
of the current file locally, each fetch shown as a
transcript notice. Requests estimate at chars/4 against a
~8,000-token soft cap (first Enter warns, second sends).
Conversations are per-file and in-memory only. Full
reference: [AI ask panel](tui/AI.md).

## Project history

P4 made the generic tier fully iterative (10,000-level indentation
no longer overflows), hardened every tier against panics on
untrusted input (per-file isolation, `ERROR path reason`, run
continues), and added property tests (`tests/property.rs`, proptest)
plus a coverage-guided fuzz target (`fuzz/`, cargo-fuzz on nightly).
P5 evaluated the tool end to end (E1–E7; see the
[P5 benchmark summary][p5-benchmark-summary]
and [benchmark results][benchmark-results]).
P6 fixed the one real tier-1 error evaluation found (a Rust doc comment orphaned by a
`#[derive]` attribute) and wrote the
[final report][section-5-of-the-historical-final-report].

[crate-choices-and-versions]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/DECISION.md
[historical-powershell-outline-experiment]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/results/powershell-root-outline-experiment.md
[early-development-notes]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/ASSUMPTIONS.md
[benchmark-script]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/bench/measure.py
[p4-benchmark-summary]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/bench/bench-p4.md
[section-5-of-the-historical-final-report]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/REPORT.md
[early-development-notes-124]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/ASSUMPTIONS.md#L124
[early-development-notes-55]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/docs/archive/early-development/ASSUMPTIONS.md#L55
[p5-benchmark-summary]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/bench/bench-p5.md
[benchmark-results]: https://github.com/black-ether/gev/blob/f6e818b1bf9b515d6b974a056d54c3f3395becce/results/benchmark.csv
