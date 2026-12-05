# ASSUMPTIONS.md — rrg P0 (ambiguities resolved while building)

Every choice below was made unilaterally where the spec left room, so P1
can challenge it. Nothing here overrides the spec; where the spec is
explicit, the spec wins.

1. **Exact version pins, not ranges.** All dependencies are `=x.y.z` and
   Cargo.lock is committed, so a later build reproduces P0 exactly.
   Trade-off: bumps are manual. (DECISION.md records the rule.)
2. **Tree-sitter core is the latest (0.27.2), not the 0.25-era pairing
   the spec anticipated.** The spec warned grammar crates "frequently
   conflict with the core crate version" — 0.27.2 + tree-sitter-rust
   0.24.2 was verified to build and parse cleanly, so latest was kept.
3. **CLI parsing via clap derive.** The depth positional shorthand
   (`rrg path/to/file.rs 3`) is resolved after parsing, not by clap:
   the last path is treated as depth iff it parses as an unsigned int
   AND does not exist as a path. An explicit `-d/--depth` always wins
   and the shorthand arg then stays a path. Covered by unit tests in
   `src/cli.rs` (including a numeric directory name staying a path).
4. **`get` ids are parsed as strings** (`Vec<String>`) in the CLI struct;
   numeric validation and the "unknown id, valid range is ..." error land
   in P1 with the section lookup.
5. **P0 stubs exit 2 with a stderr message** ("not implemented yet (P1)")
   for both outline and `get`. This is deliberate: P0 proves the CLI
   parses and the grammar works; it does not fake output. `--help` and
   `--version` work fully.
6. **Section model fields are as specced**, with `hidden_descendants`
   computed at render time (serde-skipped), not stored by producers —
   producers cannot know the requested depth.
7. **Fixture scope.** `fixtures/rust/sample.rs` covers one `use`, one
   struct with doc comments, one `impl` with two methods, and `main`
   with a line comment — enough to assert the four node kinds P1 will
   map first. More fixtures arrive with P1's mapping.
8. **No LICENSE file yet.** The spec does not name one; left for the
   parent/Jo to decide (same open question as context-prep).
9. **Release `opt-level = 2`, not 3.** Build time on the 1.5-core cell
   vs. runtime gain; revisit with benchmarks.
10. **`anyhow` added** although not in the spec's expected-needs list
    (see DECISION.md) — uniform error plumbing for `main`/`run`.
11. **Pre-existing `eval/corpus/` directory left untouched.** It was
    already present (empty) when P0 started; P0 added nothing under it.
12. **`.gitignore` ignores `target/` only; Cargo.lock is committed.**
    (An early draft accidentally listed Cargo.lock as ignored; fixed
    before the first commit.)
13. **Unused-dependency warnings left as-is in P0** rather than silenced
    or trimmed — the crates are P1 foundation, and removing them would
    just re-add them next phase.

# P1 (2026-11-30) — data model, tier 3, CLI outline and `get`, core tests

14. **Partition invariant, refined.** The spec's literal reading
    ("every non-blank line belongs to exactly one leaf section") is
    unsatisfiable together with nesting: a section's own declaration
    and closing lines belong to the section, not to any leaf. P1
    verifies the refined invariant (`rules::verify_tree`): every
    non-blank line is covered exactly once — by a leaf section, or as
    a header/trailer line of the nearest ancestor section (a line
    inside a section's range but in no child's range). Blank lines
    inside a section's range are covered at most once. Verified on
    the whole eval corpus (2,794 files, 0 violations).
15. **Content hash is FNV-1a, first 6 hex chars** (`rules::fnv1a_hex`),
    computed over the raw file bytes. std's `DefaultHasher` is
    randomly seeded per process and is never used for `@hash`.
16. **Section model additions.** `synthetic` (gap sections, `part
    k/n` splits, merged groups) and `gap` (gap sections only, used
    for `synthetic_gap_line_share`; serde-skipped). `Stats` per spec
    §4 plus the raw counts the shares derive from
    (`synthetic_gap_lines`, `error_region_lines`). `splits` counts
    `part k/n` sections created; `merges` counts groups formed.
    `Stats::aggregate`'s median is a median-of-medians approximation;
    the CLI total recomputes the exact pooled median from the trees.
17. **Heading detection is language-gated** (`tier3::heading_styles_for`):
    ATX `#` / setext / `[section]` / standalone `===` apply to
    Markdown, plain text and unknown files; `[section]` only to
    TOML/INI/Make/Dockerfile/CMake; nothing to code languages — in
    Python `#` is a comment and `[x]` is an expression, not a heading.
18. **`--tier auto` silently uses generic in P1** (the tree-sitter
    mapping lands in P2, profiles in P3). Explicit `--tier
    treesitter|profile` print one stderr notice per run and fall back
    to generic. `Detected.tier` records what auto resolves to now;
    `Detected.kind` (`Grammar`/`ProfileOnly`/`Unknown`) records the
    planned class for P2/P3 hookup.
19. **Depth reduction.** `--max-tokens` estimates tokens as chars/4
    of the rendered text (excluding the note line), reduces depth
    until it fits or depth 0, and prints `# depth reduced 3 -> 1 to
    fit 800 tokens` as the first stdout line (text) or a `depth_note`
    field (JSON). JSON is one object per file (JSONL), with full
    (untruncated) descriptions/comments, sections pruned to the used
    depth, and stats always included.
20. **`get` details.** A separator `--- path#id L40-92 ---` is printed
    before *every* requested block (including the first), so each
    block is self-identifying. `--hash` compares case-insensitively
    after stripping a leading `@`. `PATH#ID` splits on the last `#`
    only when the suffix is all digits, so paths containing `#` work.
    `get` reuses the top-level `--max-section-lines` / `--merge-min` /
    `--lang` / `--tier` for outlining; depth/max-tokens/sig-len do
    not apply. `ids` is optional at the clap level (a path may carry
    the only id); `run_get` enforces "at least one id" with exit 2.
21. **Skips are not failures.** Binary (NUL) and over-`--max-file-bytes`
    files print a `NOTICE … skipped: …` line to stderr and exit 0 for
    the run; nonexistent/unreadable files print `ERROR path reason`
    and exit 1 if any file failed. Empty files outline to a header
    line only, exit 0.
22. **Minified threshold is 2,000 chars per line** (paragraph becomes
    one opaque `minified` section). Measured on the eval corpus:
    longest legitimate code line in 2,943 text files is 1,926 chars
    (a Tcl test); minified lodash.js is 4,143; single-line SVGs are
    3,400–10,600.
23. **Clamps.** `--max-section-lines` clamps to ≥ 1,
    `--merge-min` to ≥ 2 (a value of 1 would merge singletons into
    `kind (1 items)`). `--sig-len`/`--comment-len` truncate to N
    Unicode scalar values and append `…` (total N+1 scalars).
24. **Text layout.** Range-first, like the comment-section
    script: the range (`L{start}` or `L{start}-{end}`) is a flat
    left column, padded to the widest displayed range so the `|`
    separator lands at one column; the depth indent (two spaces
    per level) goes after the `|`, before the kind, so the
    structure shows in the description. Then ` | `, then the
    kind and description. Section ids (`[N]`) appear only
    with `--ids`, after the separator, so the range column stays
    aligned in both modes. `(+N)` (hidden descendants) and ` *`
    (line/find mark) follow the description; comment renders as
    `   // …` regardless of language. A closed downstream pipe
    (`rrg … | head`) exits quietly with 0 instead of panicking
    on EPIPE.
25. **Directory walk.** `ignore` crate with `require_git(false)` so
    `.gitignore` is respected outside git repos too; hidden files are
    skipped; symlinks are not followed, plus a visited-inode guard,
    so symlink loops cannot hang. Direct file args bypass gitignore.
    Multiple files are outlined in parallel (rayon) and collected in
    input order, so output stays deterministic.
26. **Comments.** A shebang line is never attached as a comment (it
    is skipped for the description search). A license-looking leading
    comment block becomes its own synthetic `header` leaf only when
    it is its own paragraph at the top of the file; attached to a
    real declaration it is dropped as a comment but the range is
    kept. Multi-line `/* … */` / `<!-- … -->` blocks are tracked via
    effective indents (continuation lines inherit the opener's
    indent); a blank line inside such a block still splits
    paragraphs (P1 limitation).
27. **Generic-tier limitations (tree-sitter tiers will do better).**
    Multi-line signatures put continuation lines in the body, not
    the header. `else:` / `} else {` blocks become siblings of their
    `if`, not children. A comment block does not move across a
    heading boundary to attach to the heading below it.
28. **Unused crates in P1.** `anyhow` is no longer used (main returns
    `ExitCode` directly) and `toml` is still unused (P3); both stay
    pinned per P0 — removing them would just re-add them. The
    remaining build warnings are dead code for P2/P3 foundation
    (`tier1`/`tier2` functions, `verify_tree`, `descendant_count`).
29. **Tests use plain process spawning** (no `assert_cmd` dep — one
    less dependency for a test-only need). The suite runs as root, so
    the unreadable-file case is covered with a dangling symlink
    instead of permission bits.
30. **A file literally named `get`** cannot be outlined as `rrg get`
    (clap reads it as the subcommand); use `rrg ./get`.

# P2 (2026-11-30) — tier 1: tree-sitter, override table, comment attachment, snapshots

31. **Parse timeout is 5 s** (`Tier1Options::parse_timeout_micros`
    default 5,000,000), implemented via the tree-sitter 0.27
    progress callback — `set_timeout_micros` no longer exists
    (see DECISION.md). A timed-out parse falls back to generic.
32. **Error-share threshold is 0.25** (`DEFAULT_ERROR_SHARE_FALLBACK`):
    if more than a quarter of a file's lines sit inside ERROR/MISSING
    nodes, the whole file falls back to generic. A partially broken
    file (a few error lines) stays tier 1 and reports the error lines
    in stats.
33. **A named node is a section only if it spans more than one line**
    and has a name plus a body-like field or block child. Single-line
    definitions (`fn f() {}` on one line) are not sections; their
    lines become gap leaves. This is the spec's policy, applied
    generically — not a per-language exception.
34. **Zero sections from a grammar falls back to generic**
    (reason `no-sections`), so a file of one-line definitions still
    outlines instead of printing nothing.
35. **`.tsx` is its own language id** (`tsx`), routed to
    `LANGUAGE_TSX` from the same tree-sitter-typescript crate.
    (Originally `.tsx` detected as `typescript` and parsed under
    `LANGUAGE_TYPESCRIPT`; JSX then produced ERROR nodes and
    JSX-heavy files fell back via the health check.) The TSX
    grammar's node kinds are a superset of TypeScript's, so `tsx`
    shares the typescript override table and the typescript TOML
    profile (the tier-2 fallback finds it by extension). JSX
    elements are not sections: they are body lines of the
    component section that returns them.
36. **Clause-level sections.** Erlang functions become one section
    per `function_clause` (same name repeated); Haskell top-level
    functions are `bind` nodes (one per match); R assignments
    `f <- function(...)` are sections via the `binary_operator`
    override, and the bare `function_definition`'s `name` field
    (which holds the `function` keyword token) is rejected as a name
    so it does not double-count.
37. **Comment ranges extend sections.** An attached preceding comment
    block (or docstring / inner doc) extends the section's start line
    to the comment's first line, so comment lines are the section's
    header lines, not stray gap leaves. Precedence: preceding block
    → docstring → inner doc (`//!`, `/*!`). License-looking text
    never attaches (P1 rule, verified under tier 1 for Rust and C).
38. **Imports group into one synthetic `imports` section** when they
    are consecutive top-level imports separated only by blank or
    comment lines; only direct children of the root are collected
    (an import clause inside an import statement is not a second
    import).
39. **Snapshots are plain committed expected files, not `insta`.**
    `tests/snapshots.rs` runs the binary at `-d 3` on 18 fixtures
    and compares stdout byte-for-byte with
    `fixtures/<lang>/expected.txt`. `insta` would add a dependency
    and an interactive review workflow for a need plain files meet;
    regeneration is a documented shell loop, with the diff reviewed
    before committing. Paths are passed relative to the crate root so
    the header line is identical on every machine.
40. **Tier-3 deep-indentation recursion is out of scope.** Tier 1
    (and `rules.rs`/`output.rs`/`model.rs`) are now iterative, so
    10,000-level nesting does not overflow. Tier 3's
    `build_indent`/`finalize_list` are still recursive; a very deeply
    indented file that falls back to tier 3 could overflow. Rewriting
    tier 3 is P3-or-later work, not P2.
41. **Python module docstrings surface as `code` gap leaves.**
    A `"""…"""` docstring is string-literal content, not a comment
    node, so `gap_kind` does not label it `comment`; a blank line
    inside it also splits it into two gap leaves. The partition is
    valid (every line covered); only the kind label is plain.
42. **Fallback reasons are internal.** `Tier1Outcome` records
    `fallback`/`fallback_reason` (`parse-timeout-or-no-grammar`,
    `error-share`, `no-sections`), but the CLI only surfaces the
    resulting tier and `error_region_lines` in stats — a fallback
    prints no notice (it is normal operation, not an error), except
    `--tier treesitter` on a language with no grammar at all, which
    notes once per language.
43. **The override table is data, not code.** `src/overrides.toml`
    (embedded with `include_str!`, parsed once via `OnceLock`)
    carries per-language name/body fields, extra-section rules
    (JS/TS arrow consts, Elixir `def` calls, Zig struct/test decls,
    R function assignments) and the tier-3 document kinds
    (Markdown headings, JSON/YAML/TOML top-level keys) as
    documentation of what P3 profiles own. No grammar behaviour
    lives in it beyond field/rule selection.
44. **`Stats::aggregate` tier is common-or-`Mixed`.** P1 hardcoded
    `Tier::Generic` in the run total, which was invisible while
    everything was generic. Once tier 1 landed, a `--stats` run
    over treesitter files printed `tier=generic` on the total line
    (caught during the P2 release check). The total now reports the
    common tier when all files agree, else `Tier::Mixed` (label
    `mixed`); no single file is ever `Mixed`.

## P3 — tier 2 profiles

45. **Tier precedence is auto = treesitter, then profile, then generic.**
    `--tier profile` forces tier 2 and falls back to generic with one
    stderr notice per file when no profile matches. `--tier treesitter`
    falls back to profile (noted) then generic. `--tier generic` is
    always generic. The tier-1 health-check fallback (error share or
    no sections) now tries tier 2 first when a profile exists for the
    file's language, else generic. `FileOutline.tier` records the tier
    actually used; there is no per-region mixed tier inside one file.
46. **Profiles are embedded at build time via `build.rs`.**
    `build.rs` discovers `profiles/*.toml` and emits an
    `EMBEDDED_PROFILE_SOURCES` table (`include_str!` per file);
    `tier2.rs` parses them once into a `OnceLock<ProfileSet>`.
    Precedence by profile `id` (later wins): embedded, then
    `~/.config/rrg/profiles/` (silently skipped if absent), then
    `--profile-dir`. Profile loading is validated (bad TOML, bad regex,
    unknown block style, bad capture-group reference, two-char
    bracket, no declarations, empty id); a malformed profile is
    reported on stderr and skipped, never a panic.
47. **Declaration regexes are Rust `regex` syntax, tried in file order.**
    No look-around. The rendered description is the source line
    itself; `name_group` only feeds reserved-word filtering. A
    declaration line must be a *declaration start*: not inside a
    multi-line string/comment/heredoc and not a continuation of the
    previous line — but bracket depth does *not* disqualify it, so a
    method inside a class body is a declaration. (A separate
    `logical_start` flag, which also excludes bracket depth, gates
    indent block ends.)
48. **Continuation lines end in `,` `\` `+` `-` `&` `|` `^` `->` `=>`.**
    Deliberately *not* `/`, `=`, `%`, `*`, `.`, `>`, `<`: those end
    non-continuation lines in the fixtures (`COPY ... /`, `ENV FOO=`,
    globs, `template <typename T>`, `<div>`). A trailing-operator
    continuation is a heuristic, not a parser.
49. **Lexer blanks string/comment content, keeping delimiters.**
    Regex matching and bracket/keyword counting run on cleaned lines;
    descriptions use original lines. Raw strings (`r#"..."#`,
    C++ `R"delim(...)delim"`), template-literal `${...}` interpolation
    (treated as code), nested block comments (when the profile says
    so), and heredocs are handled. A heredoc opener is `<<` followed
    by an uppercase, dashed, or quoted marker — Ruby `arr << item`
    (lowercase append) is *not* a heredoc.
50. **End-keyword counting rules.** At most one opener per line (so
    Ruby `while x do` opens one block); an `end` counts only as the
    first word, after `;`, or sharing a line with an opener — `echo
    done` does not close, but `if x then y end` does. Words after
    `.`/`:` are method calls/symbols, not keywords. A declaration
    line with net `{` > 0, or a `{` alone on the next line, delegates
    to brace matching (K&R / shell functions). An endless/blockless
    definition is guarded only when `=` occurs outside parentheses on
    the declaration line (`def foo = 42`, Julia `f(x) = ...`); a
    Julia `struct` inside an unindented `module` is therefore not
    mistaken for a sibling.
51. **Single-line declarations are sections in tier 2.**
    Unlike tier 1 (which requires a multi-line span), `fn f() {}` or
    `sub greet {}` outline as leaves. Consequence: a file of 2,000
    single-line fns routes tier-1 no-sections → tier 2, not generic.
52. **No shipped Markdown profile, and no shipped `tags` profile.**
    The profile tier fills only top-level gaps (like tier 1), so a
    Markdown profile would drop all prose between headings — generic
    keeps it as text/code leaves and is better for `.md`. The
    `headings` and `tags` block styles are implemented and unit-tested
    with synthetic inline profiles for future use.
53. **Known tier-2 limitations (accepted).** Shell functions need `{`
    on the declaration line (or K&R `{` alone on the next line).
    Multi-line C signatures are missed (same as the P1 limitation).
    A Julia `if` inside a comprehension counts as a block opener
    (`block_open_anywhere` is Julia-only). GraphQL was considered and
    not shipped; 18 profiles (10 with grammars, 8 without) exceed the
    spec's 16.

# P4 (2026-11-30) — robustness, fuzzing, performance

54. **Tier-3 iterative rewrite preserves output exactly.** The old
    recursive `build_indent`/`finalize_list` were converted to an
    explicit-stack form with the same call/return order (a frame is
    completed before its parent resumes), so the produced trees are
    identical — the golden snapshots and all prior tests pass
    unchanged. The 10,000-level regression test exercises
    `build_indent`/`finalize_list` directly with synthetic indent
    widths (lines stay short): the end-to-end path cannot reach
    10,000 indent levels through one paragraph, because such a
    chain necessarily has a line over 2,000 chars and becomes one
    `minified` section — that is correct behaviour, not a bug
    (the first version of the test asserted the wrong count and
    caught exactly this). The deepest end-to-end indent chain is
    1,900 levels (longest line 1,908 chars), covered with a full
    partition check. `verify_tree` is O(depth x lines) and takes
    minutes in debug at 10,000 levels, so it is omitted from the
    10k test itself.
55. **Other recursion removed in P4.** `output.rs` `hidden_map`'s
    inner walk and `render_sections` (which recursed once per depth
    level, so `-d 10000` on a deep tree could overflow) and
    `model.rs` `descendant_count` are now iterative. `tier3`
    `build_heading` still recurses, but heading nesting is bounded
    by levels 1–6 (a parent heading always has a strictly lower
    level), so its depth is at most 6. `tier1` `wrapper_child` still
    recurses with a depth cap of 16. Both are documented, not
    rewritten: bounded recursion is not the hazard the task names.
    `build_heading`'s parent lookup is O(n²) in the heading count
    (each heading scans for its parent); a 2,000-heading document
    took 192 s in debug, so the regression test uses 200 headings
    (~2 s) — realistic documents have tens of headings, and the
    scaling is accepted, not fixed, in P4.
56. **Panic isolation is now two layers.** Each tier call was
    already `catch_unwind`-isolated in `cli.rs`; P4 adds an outer
    net around the whole `outline_loaded` call in `process_file`
    (covering `Stats::compute` and anything between the tier calls),
    so a panic in one file reports `ERROR path …` and the run
    continues with exit 1. The remaining `expect`/`unwrap` in
    non-test code are on internal invariants (arena indices,
    dense ids) and are now defensive `filter_map`/skip fallbacks
    instead of panics, except test-only asserts. `Stats::compute`
    clamps gap-line slices instead of indexing directly, so a
    malformed tree (start line 0, end past the file) cannot panic
    stats. Allocation failure on a corrupt id (a `usize::MAX` id
    forcing a huge `resize`) is not defended: producers assign
    dense ids via `assign_ids`, and no input can inject an id.
57. **Fuzzing: both cargo-fuzz and proptest.** Nightly
    1.102.0 is installed (synced 2026-11-30), so cargo-fuzz is the
    coverage-guided route per the task; proptest runs on stable
    inside `cargo test` so the same invariants are checked every
    run. Counts: proptest tier 3 = 1,000 cases, tier 1 / random
    bytes / rendering = 256 each. The fuzz target is bounded
    (`-max_total_time=120 -max_len=4096`); record execs per run.
    The `[lib]` target exists only so the fuzz target can call the
    tiers; the binary is unchanged in behaviour.
58. **Benchmark method.** hyperfine (fresh process per iteration,
    warmup + 30 runs, p95 from the exported JSON times) for
    cold-start and `get`; 10 runs for the 100k LOC directory.
    Peak RSS via a Python `wait4`/`ru_maxrss` wrapper because
    `/usr/bin/time` is not installed. The 100k LOC set is
    flask+preact from `eval/corpus/` as actually walked by `rrg`
    (files from the output headers; bytes/lines stat'ed from those
    paths). The 20 ms cold-start target is judged on this 1.5-core
    shared cell with its noise reported as spread, not hidden.
    Thread scaling is reported only for the thread counts actually
    measured (1/2/4 via `RAYON_NUM_THREADS`); no dedicated-core
    scaling is claimed.
59. **50 MB single-line test.** The unit test builds the 50 MB
    string in memory; the CLI test writes a 50 MB file with
    `--max-file-bytes 60000000` (the default 2 MB would skip it —
    that skip is itself already covered by the oversized test).
60. **No observable CLI behaviour changed in P4** except the
    robustness fixes themselves and one deliberate perf change:
    a file that previously would have crashed the run now
    reports `ERROR` and the run continues, and deep trees that
    previously overflowed now outline. Output format, tier
    selection, exit codes and notices are unchanged — except
    malformed-profile notices now print on first profile use
    instead of at startup (see 61).
61. **Lazy profile loading (P4 hotspot fix).** `LazyProfiles`
    (`tier2.rs`) defers parsing the 18 embedded TOML profiles
    and compiling their regexes (~10 ms/run) until a profile is
    actually consulted. A grammar-language run that stays on
    tier 1 never pays it (detection short-circuits on
    `has_grammar`); a profile-tier run or a tier-1 fallback
    pays it once, exactly as before. Consequence: `--tier
    profile` and fallback runs see the same malformed-profile
    notices as before; runs that never need a profile no longer
    print them. `rrg get` uses the same lazy set.
62. **Profiling on this box.** samply is installed but cannot
    run (`perf_event_paranoid` is 4, `/proc` read-only); per
    the parent steer no system setting may be touched, so perf
    is unavailable and profiling is by manual spans
    (`src/timing.rs`, `RRG_TIMING=1`). Span times are wall
    time per file and include thread-descheduling on this
    shared 1.5-core cell, so summed spans overstate CPU time
    under rayon parallelism; wall times (`run-outline`,
    `outline-all`) are the ground truth. The `load` span's
    14 ms single-file outlier was first-touch cache warmup
    after a rebuild (steady state ~0.08 ms), not a hotspot.

# P5 (2026-11-30) — evaluation

63. **E1 generic `defs` rows are n/a, not 0.** The generic tier
    never emits definition kinds, so its definitions-only
    prediction set is empty: precision is undefined and recall is
    genuinely 0. The first E1 run reported precision 1.0 for those
    rows (empty-set convention); it was fixed to n/a.
64. **E4 single-line sections print `L5`, not `L5-5`.** The first
    E4 run's separator regex required a range and silently missed
    2,081 single-line sections (7.3%); the run was fixed and
    re-run (0 unfetched).
65. **E6 mock outline tokens are chars/4, but the server counts
    ~1.35x more.** A 967-token (chars/4) outline measured 1,363
    real prompt tokens. The LLM leg's 5,000 chars/4 cap therefore
    leaves ~1,400 real tokens of headroom in the 8,192 context.
66. **E6 LLM outlines include attached comments** (matching the
    mock input), except in `--no-comment` runs. The first LLM dev
    run (killed by a 300 s timeout I set too low, output lost to
    buffering) omitted comments; the rerun includes them.
    Prompt processing on this cell is ~50–78 tok/s, so the LLM
    leg runs in the background; a 4,600-token prompt takes ~3.5
    minutes.
67. **E7 no-comment/no-filler/name-only are outline-content
    ablations, not tool flags** (see DECISION.md P5). Their deltas
    are BM25-specific: a real LM may use comments/signatures
    differently, which is why the LLM runs the no-comment
    contrast.
68. **Benchmark cold-start needs a quiet box.** The first P5
    measure.py run overlapped the E6 model download and measured
    p95 34.21 ms (FAIL); a clean re-run measured 13.63 ms (PASS).
    Both are reported; the clean re-run is the P5 number.

69. **E6 LLM: variant A failed structurally, variant B skipped.**
    Free-form JSON (A) gave 5/5 dev queries with no valid output
    (enumeration + basename truncation + token-cap truncation).
    One-shot (B) was not run — the failure was not wording.
    Variant C (GBNF grammar over candidate ids) gives 27/27
    valid parses. A `json_schema` response_format test did NOT
    enforce an array (returned an object); the grammar did.
70. **E6 LLM: GT file must not come first.** The model returns
    the first file's first sections on every query, so a GT-first
    outline leaks a positional hit (dev h@5 0.167, artifact).
    Reported runs shuffle file order (seed 7); the GT-first run
    is preserved separately and not reported.
71. **E6 LLM: 0/20 is a model-capability finding.** Qwen2.5-
    Coder-0.5B-Instruct cannot rank outline sections by relevance
    in this setup (first-file-first-5 on every query, with or
    without comments). BM25 on the same outlines gets h@1
    0.50–0.67, so the outline carries the signal. Do not read the
    LLM 0 as an outline-quality score.
72. **E6 token cap is real tokens, 6,800, via /tokenize.**
    chars/4 underestimates by up to ~2x on comment-heavy
    outlines. 18/32 test queries exceed the cap as 5-file
    depth-2 outlines — that candidate-set size does not fit an
    8k-context 0.5B model. The cap was kept identical across
    dev/test for comparability.
73. **E6 LLM: grammar allows duplicate ids.** e6-11 returned
    `call.go#1` twice (parsed 4, dropped 0). Duplicates are
    deduped by the parser, not counted as dropped.

# P6 (2026-11-30) — final report + the E1 attribute bug

74. **E1 hand-check bug FIXED in P6 (was: document-only).**
    Reproduced with the P5 binary on
    `eval/corpus/ripgrep/crates/searcher/src/testutil.rs`: the
    doc comment L16–22 + `#[derive(Clone, Debug)]` L23 sat as a
    `code` gap leaf while `struct RegexMatcher` started at L24.
    Root cause: tree-sitter keeps a Rust `attribute_item` as a
    sibling of its item (not a wrapper, not a candidate), so
    `attach_comment` looked for a comment ending exactly at
    `start_line - 1` and found the attribute line instead of the
    comment. Fix (small, in `src/tier1.rs::attach_comment` only):
    skip contiguous single-line attribute lines (`#[...]`,
    `#![...]` excluded) immediately above a candidate before the
    comment-block walk, and extend the section range to the first
    attribute line even when no comment precedes it. Verified on
    the real file: `RegexMatcher` L16–28 with its comment,
    `TesterConfig` L680–687 (was L681), `mod tests` L726–797
    (was L727). One regression test added
    (`rust_doc_comment_with_derive_attribute_attaches`); full
    suite now 140 tests, all passing; golden snapshots unchanged
    (no fixture uses `#[derive]`). Limitations, accepted:
    multi-line attributes (a `]` not on the `#[` line) are not
    skipped; a single-line tuple struct such as `KitchenSink`
    (`struct KitchenSink(Vec<u8>);`, one line) is still not a
    section at all under the standing single-line rule (33), so
    its doc comment + derive remain a gap leaf by design, not by
    this bug. E1 agreement numbers in `results/` were measured
    with the pre-fix binary; the fix moves a small number of
    tier-1 boundaries on attribute-bearing files, so a re-run
    would shift a few E1 rows slightly (direction: toward the
    hand-check).
75. **REPORT.md numbers trace to files, not memory.** Every
    number in REPORT.md cites its source file under `results/`,
    `bench/`, or a P6 run performed while writing it (cargo test
    counts, clean-checkout verification). The E6 per-language
    mock table in REPORT.md §6 was recomputed in P6 from
    `results/e6-traces/*.json` + `eval/e6-queries.json`
    (h@1 24/42 = 0.571 and h@5 34/42 = 0.810 reproduce the
    published E6 totals exactly).

76. **Windows build (fixed 2026-11-30, post-P6):** `src/cli.rs` used
    `std::os::unix::fs::MetadataExt` (`dev()`/`ino()`) for the
    symlink-loop guard, so the crate did not compile on Windows
    (E0433/E0599). Fixed by keying the guard on the canonical
    directory path instead — portable, and the same code path the
    Linux symlink-loop test exercises. The obvious Windows
    alternative (`volume_serial_number()`/`file_index()`) is
    nightly-only (`windows_by_handle`, rust-lang/rust#63010), so it
    cannot be used on stable. Verified: 140 tests pass on Linux;
    the exact function type-checks for `x86_64-pc-windows-msvc`
    in a scratch crate under `.tmp/wincheck/` (full cross-compile
    of rrg itself is blocked on this Linux box by the missing MSVC
    `lib.exe` for the tree-sitter C build, so Jo's Windows build
    is the final check).

77. **PowerShell experiment (branch `experiment/powershell-root-outline`,
    2026-11-30, post-P6):** open ambiguities, recorded not resolved.
    (a) The target was codecore's 32-line shape (rrg is a structure
    outline tool), with codegos's 14-line comment outline as the
    reference for what the author's own markers say matters — Jo has
    not said which count rrg should aim for, and the branch lands at
    27 sections, between the two. (b) pp.ps1's `/* */` comments
    (two of them, not valid PowerShell — should be `<# #>`) are
    treated as code by all three tools and by the new profile's
    lexer, which only blanks `#` and `<# #>`; whether they should
    count as comments is undecided. (c) The `brace_end` shared-line
    rule has a known edge: a pathological line like `} {} {`
    (a closer, an empty block, then an opener) may end the block at
    the previous line instead of on it; no real code in the corpus
    hits it. (d) A blockless declaration line ending in a trailing
    operator after a balanced bracket group (e.g. `foo(a) +`)
    loses its continuation lines under `blockless_end`; no profile
    declaration has that shape. (e) The license-header block stays
    5 gap/comment nodes in rrg vs 0 in codecore (codecore drops
    comments entirely); rrg deliberately keeps comment nodes as
    `comment` sections. (f) This branch does NOT re-run E1, so the
    published E1 numbers still describe the pre-fix binary; the
    `brace_end` changes could move tier-2 numbers slightly.
    DECISION.md / REPORT.md / bench/ are frozen P6 records and were
    left untouched; only README.md counts were updated (18 → 19
    profiles). Full write-up:
    `results/powershell-root-outline-experiment.md`.

78. **Tree output mode (branch `experiment/powershell-root-outline`,
    2026-11-30, follow-up):** a new `--tree` flag renders the same
    outline without `[N]` ids (`src/tree.rs`). The default numbered
    format, ids, and `rrg get` are untouched — tree mode is the
    ID-free reading view, the default mode is the one `get` addresses
    (Jo noticed `get` exists mid-task; the split is deliberate, not a
    workaround). `--json` wins over `--tree` when both are given.
    Jo's hand-drawn example is a reference, not an exact spec
    (confirmed 2026-11-30 22:13 CST): the renderer reproduces its
    shape and structure by rule, and where the reference is loose or
    approximate the rule's honest output wins, with the difference
    listed in the write-up. The reference's underivable items
    (its title wording, param "(6 children)", "(3 children)" on a
    2-child node, "(6 children)" on 7 switch cases, "~1,380 lines"
    for a 2,376-line span, semantic branch paraphrases, the `=`/`→`
    split, lowercased titles) are listed there, not faked.
79. **Tree mode, description line:** the file title uses the leading
    comment block's `Purpose:` text verbatim (one trailing `.`
    stripped), falling back to the block's first content line, else
    the basename alone. A shebang line is never the description.
    The header summary is `© <rest>` from `Copyright` plus
    `<name> <version>` from `Licensed under …`, else the first
    content line; the header block stops at a group-marker line, so
    pp.ps1's header is L1-18, not L1-19.
80. **Tree mode, groups:** only unindented (column-0) `#region` /
    `#T<digits>|` lines create groups; indented `#region` lines
    inside a block (e.g. inside a `switch`) are nested regions, not
    top-level groups. `#endregion` never moves a group boundary.
    Groups tile by openers only. Comment-headed sections are detected
    from the source lines, not the model's `gap` flag (profile
    sections are not gap leaves).
81. **Tree mode, statement summaries:** assignments render as
    `$x → <rhs>` uniformly (the reference mixes `=` and `→` with no
    rule); Join-Path resolves `$PSScriptRoot` to `<script dir>` and
    `$PWD` to `<$PWD>`, other `$var` resolve through the per-leaf var
    map when assigned earlier in the same leaf; `$X in 'a', 'b', 'c'`
    renders as `X in a / b / c`; a bare-identifier assignment
    (`VERSION = "1.0.0"`) renders the same way, with `let`/`const`/
    `var`/`final`/`mut` skipped. A control-flow header renders as
    the header with its trailing `:`/`{` stripped. A here-string RHS
    renders as just its opener (`@"`). The fold ignores openers
    inside strings and strips a leading `}`. Blank separator lines
    go between top-level groups only, never between bare sections.
82. **Text renderer de-duplicates the kind keyword:** the numbered
    text output used to print `[3] enum pub enum TierOpt {` — the
    kind column plus a description that itself starts with the
    keyword. `output.rs` now strips the redundant leading keyword
    in the text renderer only (`dedup_kind_prefix`): a leading `}`
    (else/elseif/catch chains), `pub` / `pub(...)` (possibly
    spanning tokens), `fn` modifiers `async`/`const`/`unsafe`/
    `extern` (+ an ABI string after `extern`), then the kind token
    itself when it matches exactly. The stored model, JSON output,
    and `get` are byte-identical (21 JSON outputs compared, modulo
    the run-varying `parse_time_ms`). The remainder guard is a
    letter check, not the alphanumeric check in the brief: a
    statement like `code = 5` (kind `code`) would otherwise mangle
    to `= 5`. `param(` stays duplicated (`[6] param param(`) by
    that guard — stripping would leave just `(`; a param-specific
    rendering would be a separate change. E1/E2 read JSON
    descriptions (`rrg_json`), so their numbers are unaffected by
    this text-only change; E1 was not re-run.
83. **`--standalone-comments` flag:** comments that would attach
    to a following declaration become their own `comment` sections
    instead of a trailing `// ...` annotation. Section-or-annotation
    rule: a comment is either a section or an annotation, never both,
    so with the flag on the items below lose their annotations
    entirely (verified: 0 annotations on cli.rs and pp.ps1, down
    from 18 and 3). Default (flag off) is byte-identical to the
    pre-flag output — verified on cli.rs and pp.ps1 in default,
    `--tree`, and `--json` modes (JSON modulo the run-varying
    `parse_time_ms` and the path label). The flag covers the
    tree-sitter tier (`attach_comment` returns before the comment
    walk, but the `#[derive]`-style attribute walk still runs, so
    a struct still starts at its attribute line) and the profile
    tier (same shape: decorator loop still runs, comment walk
    skipped), and `--tree` mode, which renders from the same
    section tree. The generic tier is out of scope: its
    leading-comment annotation is produced intra-section in
    `finalize_one`, so splitting it out would need re-splitting
    sections; its `postprocess` call passes `false`. Two
    consequences of the no-attach path, both implemented in
    standalone mode only: (a) gap runs are split at comment/code
    boundaries (`tier1::gap_leaves` / `tier2::gap_leaves`), so a
    comment contiguous with uncovered code above it becomes its
    own section instead of being swallowed into a `code` gap leaf
    (e.g. pp.ps1 `#0.3| Set Configuration` L130, previously the
    `if`'s annotation inside a code run); a line counts as a
    comment when it is a line comment for the language, or a line
    of a multi-line block comment with no code on it (tier1:
    tree-sitter `CommentNode` text; tier2: lexer `block_spans`
    plus the profile's block delimiters — the `<#` opener would
    otherwise be misclassified). (b) `mergeable_kind` excludes
    `comment` leaves when standalone is on, so 4+ consecutive
    one-line comment sections stay separate instead of merging
    into `comment (N items)`; a file with many lone comments
    therefore grows more top-level sections (cli.rs 30 -> 48,
    pp.ps1 27 -> 36). Comments that already become sections
    (file headers, blank-line-separated separators) are
    unaffected. A `clean_title` fix rides along: tree mode
    stripped only one `//`, so a `///` doc comment rendered as
    `/ Tier selection...`; it now strips all leading slashes
    after the `//` strip (default tree output unaffected — `///`
    comments never reached it as sections). E1 was not re-run
    (default model unchanged; flag-on model is a different
    outline, not a re-measurement of the same one).

84. **`line` / `find` subcommands and `--showrest` (2026-12-01):** `rrg line <spec> <file>` shows exact lines with 2 lines of context each side; spec is a number, a range `A-B`, or comma-separated items (`3,10-12`); `rrg find <regex> <path>` searches a file or a directory (recursive, gitignore-respecting, sorted — the `collect_files` walk) with the same display. Rendering follows `get`: `  42 | code` lines, `>` on requested/matching lines, `|` on context lines, one `--- path L… ---` header per block (labels collapse consecutive targets to ranges, e.g. `L3, L10-12`); overlapping or touching context windows merge so no line prints twice. A target past the end of the file is an error (exit 1); a range whose start is in range but whose end runs past the end is clamped with a stderr warning, never silently. `0`, reversed ranges and non-numeric specs are errors (exit 1). Context: superseded — item 90 kept `--context` (default 2, flag > config > default) and item 93 removed it entirely, along with the config file. `find` uses the `regex` crate (already a dependency — no new crates); `-F/--fixed-strings` is literal `str::contains`. Invalid regex is a usage error (exit 2); no matches prints `rrg: no matches for '<pattern>' in <path>` on stdout and exits 1 (grep convention). `--showrest` (both commands) appends the file's depth-1 outline exactly as the outline command prints it (header included), with sections containing shown lines marked ` *` after their range (implemented as `render_outline_text_marked` in `output.rs`; the normal path passes `None` and is unchanged — golden snapshots unmodified, default output byte-identical). With `find`, each matched file gets its own outline after its matches, marked with that file's match lines. File loading reuses `load_text_file` with `--max-file-bytes` (default 2 MB) and the NUL/binary guard; `line` needs no outline unless `--showrest` is given. E1 was not re-run (no model change). No new dependencies were added.

85. **Compiler warnings cleanup (2026-12-01):** Jo's Windows release build showed 5 warnings (build still succeeded); all 5 are platform-independent and were reproduced on Linux. Fixes: (1) `lines.rs` `label_for`: `let mut flush` → `let flush` — the closure takes its state as parameters and captures nothing mutably. (2) `tree.rs` `leading_header`: `summary` is now a single `let summary = match (copyright, license) {...}` instead of `let mut summary = None` reassigned later. (3) `LanguageOverrides.handler`: kept, with `#[allow(dead_code)]` and a comment — it is documentary config (overrides.toml: `"generic"` means tier 1 has no grammar and tier 3 handles it), populated for 4 languages and pinned by a test; no production code reads it. This is the one deliberate `allow` in the fix; no blanket allows were added. (4) `LanguageOverrides.label_rule` and the `LabelRule` struct: removed — nothing read them anywhere, no entries in overrides.toml used them, and the TOML itself said "currently unused ... kept as schema for P3 if needed"; the TOML doc lines were removed too. Serde ignores unknown keys, so a future TOML entry would be ignored rather than breaking the load; verified by the full suite and outline runs. (5) `anyhow`: removed from Cargo.toml (and Cargo.lock) — grep showed no use in src/, tests/, or build.rs. A sixth warning surfaced in the test build only: a duplicated `#[test]` attribute on `c_function_pattern_does_not_claim_if_statements` in tier2.rs (pre-existing typo, not in Jo's list); removing the duplicate dropped the lib test count 121 → 120 — the duplicated attribute had registered the same test twice, so no test was lost. Final state: `cargo build --release`, `cargo build`, `cargo test --release`, and `cargo test` all produce zero warnings; 177 tests pass (120 lib + 51 CLI + 4 property + 2 snapshot) in both profiles. Outline output byte-identical before/after on cli.rs (36 lines) and pp.ps1 (28 lines). E1 was not re-run (no model change).

86. **Range-first text layout + `--ids` flag (2026-12-02):** (`--ids` removed by item 93.) the
    numbered text format changed from `[id] kind desc ... L…`
    (left part padded to a fixed 46 columns) to range-first,
    mirroring the comment-section script: `L{start}[-{end}]`
    (padded to the widest displayed range) ` | ` kind + desc,
    with `(+N)` and ` *` after the description instead of after
    the range, and `   // …` still last. Section ids are off by
    default and appear only with `--ids`, after the separator
    (`L14-95 | [3] fn helpText() string {`), so the range column
    stays aligned in both modes. The `RANGE_COLUMN` constant is
    gone. `--tree` mode is unaffected (already ID-free and
    range-first for detail lines); JSON is unaffected (still
    carries ids); E6 uses `rrg_json`, so it is unaffected too.
    The E1/E5 numbers in `results/` and REPORT.md were measured
    with the old 46-column layout — the model is unchanged, only
    the text rendering, so a re-run would shift token counts
    slightly (down, since ranges are shorter than 46 columns)
    but not boundaries. 19 golden snapshots regenerated; 179
    tests pass, 0 warnings.

87. **Global `|` alignment (2026-12-02):** the range-first layout
    first padded the range to the widest range string, so the `|`
    stepped right 2 columns per depth level (the indent sits before
    the range). Jo found depth 2+ messy; the fix pads to the widest
    `indent + range` instead (`max_range_width` renamed
    `max_prefix_width`), so the `|` lands at one column across all
    depths and shallow lines absorb the extra padding (2 spaces per
    depth level present). Depth-1 output is byte-identical; 15
    golden snapshots regenerated (nested lines unchanged, top-level
    lines gained the indent's worth of padding); 179 tests pass,
    0 warnings.

88. **Indent after the `|` (2026-12-02):** the global-`|` fix
    (item 87) aligned the separator but made descriptions flush,
    so depth showed only in the range's small indent. Jo asked
    whether that removed the depth structure; the answer is it
    weakened it. The indent now goes after the `|`, before the
    kind: the range is a flat left column, the `|` aligns, and
    the description indents two spaces per level. `max_prefix_width`
    reverted to `max_range_width` (widest range string only).
    Depth-1 output is byte-identical to the range-first layout;
    15 golden snapshots regenerated; 179 tests pass except one
    pre-existing property failure (see item 89).

89. **Pre-existing tier1 property failure (2026-12-02, found by
    proptest during the Option B run, NOT caused by the format
    change):** `mutated_inputs_keep_tier1_invariants` fails on
    `struct S { f: i32, }impl S { ... }` — when `}` and `impl`
    share one line, tier1 produces overlapping sibling sections
    near L3 (`verify_tree` Err "sibling sections overlap near
    L3"). Verified pre-existing by running the property test on
    the clean tree (stashed format changes): same failure.
    Proptest saved the seed to `tests/property.proptest-regressions`
    (untracked), so the failure replays on every run until tier1
    is fixed. The format change itself is unaffected (renderer
    only). Fixing the tier1 boundary is a separate task.

90. **`line` redesigned: outline + inline code, `--showrest` removed (2026-12-03):** Jo: the old `line` (exact lines with context, `--- path L… ---` blocks) was grep-replaceable, so it now prints the file's outline with the requested lines inlined as code directly under their section — the outline is the base view, the requested line/range is highlighted, the rest is unchanged. Rendering: `render_outline_text_with_lines` in `output.rs`; each shown line goes after the outline line of the deepest *displayed* section containing it (depth from `-d`, default 1), marked `>` for targets, same `N > code` style as `find`, indented one level under its section. Code lines are interleaved with child sections in source order (a section's own code between two children prints between them, not bunched under the header) — implemented by turning `render_sections` into a work-item stack (`RenderItem::Section` / `RenderItem::CodeLine`) that merges each section's code lines with its children by line number. Lines in a gap (blank line between sections, or a comment dropped by `--no-comments`) attach to the nearest preceding displayed section, else the first section. The inlined code is verbatim source — comments included — whatever `--no-comments` does to the outline (verified: `--no-comments line 1` on a comment target shows `1 > // Header comment.` while the outline drops the annotation). `--showrest` is gone entirely (flag, `showrest_outline`, `render_outline_text_marked`, and the ` *` mark mechanism in `render_sections`/`render_at_depth_marked` all removed); `find` keeps its block output and loses `--showrest` too — its own inline treatment is a later decision. spec parsing, validation, clamping, and exit codes unchanged. (Item 93 later removed `--context` entirely: `line` shows exactly the requested lines, no context.) `line` renders the numbered text outline by default and ignores `--json`; `--tree` is honoured since item 96. Depth 0 is clamped to 1. Tests: `line_single` / `line_list` rewritten for the new format, `line_context` negative checks use the indented code-line form (`  5 |`) so they don't match outline ranges (`L1-5 |`); new tests for the `--no-comments` case and depth-2 interleaving. 122 lib + 51 CLI tests pass; the only failure is the pre-existing tier1 property seed from item 89, unchanged. E1/E5/E6 not re-run (no model change; `line` is a display change only).

91. **Text header drops tier and hash (2026-12-03):** Jo: not a fan of the `tier=treesitter  @d128b8` tail on the header line. The header is now just `{path}  {lang}  {N}L` (e.g. `src/parser.rs  rust  412L`). The tier and hash are NOT removed from the model: the tier is still in JSON output (`"tier"`) and `--stats`, and the hash is still in JSON output (`"hash"`). (Item 93 later removed `get`, so `--hash` is gone too.) Tests that observed the tier through the header now use `--json` (the tier-selection, profile, auto-tier, and empty-file tests); the EPIPE test now checks the header's path/line-count instead, and the single-line-fn tier-1-fallback case moved into the auto-tier test as a JSON check. 19 golden snapshots regenerated (header line only).

92. **Outline flags are global, work after the subcommand (2026-12-03):** Jo ran `rrg line 43-50 file --no-comments` and clap rejected `--no-comments` after the subcommand. The outline-shaping flags in `OutlineOpts` (`depth`, `sig_len`, `comment_len`, `standalone_comments`, `no_comments`, `tier`, `profile_dir`, `lang`, `max_file_bytes`, `max_section_lines`, `merge_min`) are now `global = true`, so they work before or after a subcommand. `--ids` was deliberately NOT made global: it collided with `get`'s `ids` positional and panicked clap ("Mismatch between definition and access of `ids`"). `--json`, `--stats`, `--max_tokens` stay top-level-only (subcommands ignore them; accepting them after a subcommand would silently do nothing). `--tree` is now global and `line` uses it (item 96). New test `line_outline_flags_work_after_subcommand`. (Item 93 later removed `--ids` and `get`, so the collision is gone.)

93. **`--context`, `get`, `--ids`, and the whole id system removed (2026-12-03):** Jo: "no need for --context to exist" and "remove the get command and the id things". Keep it simple: `line` and `find` now show exactly the requested / matching lines, nothing extra; `get` is gone, so there is no way to address a section by id and no reason for ids to exist. Removed: the `--context` flag (`FocusOpts`) and the config file (it existed only for `line_context` / `find_context` — `RrgConfig`, `load_config`, `resolve_context`, `RRG_CONFIG` all gone); the `get` subcommand (`GetOpts`, `run_get`, `split_path_id`, `--hash`); the `--ids` flag and `[N]` text rendering; the `id` field from `Section` (`Section::new` drops its first argument), `assign_ids`, `find_by_id`, `max_id`; the `"id"` field from JSON. Internal maps that were keyed by id are now keyed by section address (`*const Section`): `hidden_map` in `output.rs` (it previously cloned the tree and keyed by the clone's ids — the clone's addresses differ from the originals', so the map is now computed directly from the original sections), `assign_inline_lines` / `InlineCtx.by_section`, `section_json`'s per-id vector, and `compute_hidden_counts` in `rules.rs` (same post-order algorithm, HashMap keyed by address, no `unsafe`). `get`'s `--context` is gone too (`get` itself is gone). `verify_tree` error messages now name the section description instead of `[id]`. Tests: the `get` tests, `line_context_flag_and_config`, `id_assignment_is_preorder_from_one`, `id_stability_under_tier1_at_depths`, `ids_stable_across_depths`, and the dense-id property check are removed; `outline_loaded_assigns_stable_ids` became `outline_loaded_is_deterministic` (same descriptions in the same order); the JSON test asserts no `"id"` key. README and this file updated throughout. 117 lib + 43 CLI tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged. E1/E5/E6 not re-run (no model change to the outline itself).

94. **No labels that are not in the source (2026-12-03):** Jo: "get rid of any labels that's not part of the source code". The text outline now shows only the file path as the header (no language, no line count), the range, and the section's own source text — no kind label (`code`/`fn`/`type`/`method`/`imports`), no `(+N)` hidden-child count, no ` (N children)` / ` (N lines)` tree suffix. Removing the kind also removed `dedup_kind_prefix` (it stripped `func`/`def`/`function` from the description because the kind was shown; with no kind shown the description keeps the full source line, so `func main() {` prints as `func main() {`, not `fn main() {`). The ` // comment` trailing annotation stays: it is the section's own doc comment, source text. The `(+N)` machinery (`hidden_map`, `collapse_suffix`, `EXPAND_MAX_LINES`) is deleted. JSON also dropped `"kind"` (2026-12-03, same day): Jo said the E6 model evaluation is not needed, so the harness's `s['kind']` dependency is moot — E6 will not run as-is. The `kind` field stays in the `Section` model (the tree renderer matches on it for if/elseif/else/comment/code), it is just not emitted. `--stats` stderr still reports tier/language.

95. **Inline-line indentation: marker aligns with `|` (2026-12-03):** Jo: the inlined code lines in `line` were "a little messed up" — the `>` sat 2 columns left of the outline's `|`. Cause: the inline number was right-aligned to the digit width only, with the depth indent placed *before* the number. Fix: the number is right-aligned in the range column (same width as the outline's range, so `>` lines up under `|`), and the depth indent goes *after* the marker, so the code sits one level under its section. `InlineCtx.num_width` is gone (the range width is already computed in `render_sections`). CLI assertions updated to the new spacing (`3 >       let a = 1;`). Verified on Jo's 4-language `order_service` example (Go/Python/JS/Rust): the `>` aligns with the `|` in all four.

96. **`line` honours `--tree` (2026-12-03):** Jo ran `rrg --tree line 23-29 file` and got the numbered view, not a tree. `line` now renders the tree when `--tree` is set, with the requested lines as detail leaves under their section — the tree's own detail layout (range-first, under the section's child prefix), the label carrying the `>` / `|` marker ahead of the verbatim source line. No column alignment is needed in the tree; Jo said the look does not have to match the numbered view. Implementation: `assign_inline_lines` / `InlineLine` are `pub(crate)` (shared with the tree); the `by_section` map is threaded through `render_outline_tree` → `render_tree_at_depth` → `build_forest` → `build_member` / `build_group_members` → `build_section_node` as `Option<&InlineMap>`. In `build_section_node`: ordinary containers and member-title containers merge the section's inline lines with their children in source order (`merge_inline`, inline lines sort before a child starting on the same line, matching the numbered format); a leaf section with inline lines becomes a container titled by the section, its children just the inline lines (the self-leaf is dropped — keeping it showed the declaration twice, summarized and verbatim); childless code/imports sections headed by a comment keep their statement details, with the requested lines marked (`mark_inline_details` prefixes `> ` / `| ` on the detail whose range contains the line) instead of duplicating them; a bare leaf with inline lines becomes a container the same way. `--tree` is now `global = true` so it works after the subcommand too (`rrg line 23-29 file --tree`). New test `line_tree_shows_inline_lines_as_details`. Also removed the last non-source count label in the tree: `build_bare_leaf`'s ` (+N)` suffix is gone (item 94's rule — the `(+1)` was still showing on the Python `if __name__` line); no golden snapshot asserted it. 116 lib + 44 CLI tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

97. **Comments dropped by default; `--show-comments` opts back in (2026-12-03):** Jo: "make no comments a default behavior and change the flag to show comment". `--no-comments` is gone; the new flag is `--show-comments` (global, like the other outline-shaping flags). The inversion is a rename plus a sense flip in the tier options (`Tier1Options` / `Tier2Options` / `Tier3Options` all carry `show_comments: bool`, default `false`): every `if no_comments` became `if !show_comments`, `(!no_comments || …)` became `(show_comments || …)`. One trap: the `gap_leaf` call sites in tier1/tier2 pass hardcoded booleans for the flag, and the blanket rename did not flip those literals — they are now `true` for the standalone/show branches and `false` for the dropped-code-leaf branch. The generic tier also honours the flag now (its leading-comment annotation is dropped by default, via `finalize_one`); a leaf made only of comments still shows, because its description *is* the comment text. `--standalone-comments` only has an effect together with `--show-comments`. A pre-existing `--no-comments` bug surfaced as the default and was fixed along the way: `gap_leaf`'s description search could land on the blank line between a folded-in comment and its code line, giving an empty description (JS `L1-7` and Rust `L1-5` on the order_service example) — the search now skips blank lines too. `line`'s inlined code is still verbatim (comments included) whatever the flag does. Tests: tier test helpers opt into `show_comments: true` (they exercise the comment machinery); the drop-by-default is covered by the renamed `comments_dropped_by_default_and_restored_by_show_comments` test and CLI tests (`line_default_drops_comments_but_inline_still_shows_them`, `line_outline_flags_work_after_subcommand` now asserts the annotation comes back after the subcommand). Follow-up fixes found while checking for other issues: the tree read its file title and `Header:` node straight from the raw source lines, bypassing the flag, so comments leaked into the default tree view — `RenderOpts` now carries `show_comments` and the tree gates the title description, the `Header:` node, the heading-comment container, the bare-leaf title (which now uses the section description when dropped, since a line-based check cannot see block-comment interior lines like `.SYNOPSIS`), and comment detail lines (with block-comment state tracking for `<# … #>`, `/* … */`, `<!-- … -->`) on it; the tree's `is_comment_line` also learned the block openers `<#`, `/*`, `<!--`. The golden snapshots had been stale since item 94 (kind labels removed but snapshots never regenerated) — all 19 numbered + 3 tree expected files were regenerated from the new default and reviewed (header, kind labels, annotations, comment-folded ranges only) and now pass. 116 lib + 44 CLI + 2 snapshot tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

98. **`find` now presents like `line` (2026-12-03):** Jo: rg already does the grep form, so `find` should show matches in their structural context. `find <regex> <path>` now prints each matching file's outline (depth from `-d`, default 1, clamped to 1 like `line`) with the matching lines inlined as code directly under their section, marked `>` — the same rendering as `line` (`render_outline_text_with_lines` / `render_outline_tree` via `assign_inline_lines`, all matches as targets). `--tree` renders matches as detail lines under their section. A directory search prints one outline per matching file, in walk order; files with no matches are skipped. The old `--- path L… ---` block format is gone: `render_block` and `label_for` (and their tests) are deleted from `lines.rs`; `merge_runs` stays (used by `line`). Matching is unchanged (regex via the `regex` crate, `-F` literal, case-sensitive, verbatim source so comments match too, `--show-comments` does not affect it); no matches still prints `rrg: no matches for '<pattern>' in <path>` on stdout and exits 1; invalid regex still exits 2. This resolves item 90's deferred "find's own inline treatment". Tests: `find_regex_literal_folder_and_no_match` rewritten for the outline format, plus a `--tree` assertion. 114 lib + 44 CLI + 2 snapshot tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

99. **`--context` is back, find-only (2026-12-03):** Jo asked for it after item 98: `-c/--context N` on `find` shows N lines of context around each match, marked `|` (matches are `>`), inlined under their section like the matches themselves. It lives on `Command::Find` only (`#[arg(long, short = 'c', default_value_t = 0)]`), not in the global `OutlineOpts` — `line` still rejects `-c` (clap usage error, exit 2). Implementation: `run_find` builds `show` from a `HashMap<usize, bool>` (target wins when a line is both a match and a neighbour's context), clamped to `1..=total`. No config file, no default context — the old `--context 2` default stays gone. Tests: `find_regex_literal_folder_and_no_match` asserts a `-c 1` context line and that `line -c` errors. 114 lib + 44 CLI + 2 snapshot tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

100. **Inline lines attach to the owning section's declaration line (2026-12-03):** Found while testing `find` at depth: a class declaration line (`class Item {`) inlined under its first child (`constructor`) instead of under the class, in both the numbered and tree views — and `line` did the same. Cause: a parent and its first child fold the same header comment, so both ranges start on the comment line; the deepest-section rule (by range start) then gave the line to the child. Fix: `assign_inline_lines` (output.rs) now computes each displayed section's own declaration line — the first line in its range whose whitespace-normalized text equals its description (the description IS that line, normalized; synthetic groups with no matching line fall back to the range start) — and uses it for containment. Two render orderings needed the same notion: `render_sections` now keys a child by its own declaration line from the `InlineCtx` (which carries an `own_start` map alongside `by_section`; `assign_inline_lines` returns both), and the tree's `merge_inline` takes pre-keyed children, keyed by a new `own_start` helper in tree.rs (the existing `decl_line` does not skip `/*` block comments, so it returned the comment line for both). Tests: new `inline_declaration_line_attaches_to_its_section` (numbered `line`/`find` + tree `find`, asserting the decl line precedes the constructor). 114 lib + 45 CLI + 2 snapshot tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

101. **Member declarations are sections (2026-12-03):** Jo found `-d` showed nothing new on a Go file — the model was flat, because struct fields are not sections. The gap was wider than fields: no member declaration inside a type showed at depth 2 (Go interface methods, Rust enum variants / trait methods, C/Java/C++/C# struct/class fields, TS interface members / class fields, JS class fields). Fix (Approach A, on branch `experiment/struct-fields`): the override table gains `allow_single_line` on `ExtraSection`; `qualifies()` in tier1.rs now tries `allow_single_line` rules *before* the single-line policy reject (the rule match alone qualifies, since a member has no body by nature), then the reject, then the generic name+body policy, then the remaining extra rules (which keep the body requirement). The single-line policy for *functions* (item 33) is untouched: a single-line `fn f() {}` is still a `code` gap leaf, never an `fn` section. Rules added (overrides.toml): Go `field_declaration` + `method_elem`; Rust `field_declaration` + `enum_variant` + `function_signature_item`; C/C++/Java `field_declaration` (name via `declarator`); C# `field_declaration` (name via `variable_declaration` child); JS `field_definition` (name via `property`); TS `property_signature` + `method_signature` + `public_field_definition`. Node kinds verified against the grammars' node-types.json and live parse trees (scratch S-expression dump). A second bug surfaced while testing: a trailing comment on a parent's declaration line (`type Item struct { // [L1] type`) was treated as a "preceding comment block" for the first member, so the field absorbed the parent's line and doc comment (`ID int` showed L11-13). `CommentNode` now carries `start_col`, and `attach_comment` step 1 only counts a comment as preceding when its line has no code before it (a code line ends the block). Known limitations: Go embedded fields / embedded interface types have no `name` field, so they do not match and stay invisible; Python class attributes / dataclass fields are `expression_statement` nodes (no distinct kind), so Approach A cannot cover them — that needs a parent-context rule, a separate decision. E1 could not be re-run to measure the impact: it crashes with `KeyError: 'kind'` because JSON no longer emits `kind` (item 94) — pre-existing breakage from the kind removal, not this change; repairing E1 is a separate decision. Tests: new `member_declarations_are_sections` and `trailing_comment_does_not_extend_first_member` (tier1); `outline_loaded_is_deterministic` updated (the fixture's struct field now appears); 7 golden snapshots regenerated (Go/Rust/C/C++/C#/Java/TS, field additions only, reviewed). 116 lib + 45 CLI + 2 snapshot tests pass; only the pre-existing tier1 property seed from item 89 fails, unchanged.

102. **`Section.members` + `kind` restored in JSON (2026-12-03, Round A of the structural-reliability fix):** Item 94 removed `kind` from JSON along with the text labels, which broke JSON consumers (E1 crashed with `KeyError: 'kind'`) and made a real `fn` indistinguishable from a `code` gap leaf. `kind` is back in JSON only — text output stays label-free per item 94. The model gains `Section.members: Vec<Member>` (`Member { line, text, kind }`, omitted from JSON when empty): grouped items are now recoverable instead of living only as a count embedded in the kind string. JSON normalizes the taxonomy: a merged group's `code (6 items)` is emitted as kind `code` with 6 members, so the count lives in `members.len()`. The internal kind string is unchanged (`code (6 items)` still, so the tree renderer and existing kind assertions are unaffected). `merge_sections` populates `members` from the merged leaves; populating `imports` groups' members is a later round. Tests: `json_round_trips_and_carries_tier` (kind present, members omitted when empty), `json_members_and_normalized_kind`, `merge_tiny_runs_populates_members`, CLI `json_output_is_valid_and_carries_tier` updated (first section's kind is now `code`).

103. **Every gap leaf is `gap=true, synthetic=true` (2026-12-03, Round A):** `gap_kind` in tier1/tier2 returned `gap=true` only for `header` leaves, so `synthetic_gap_line_share` read 0.0% on every file checked — most `code`/`comment` gap leaves were indistinguishable from real sections. Now every leaf produced by `gap_leaf`/`gap_leaves` (all three tiers) is a synthetic gap: tier1/tier2 `gap_kind` returns `(kind, true, true)` for every branch, and tier3's indent-tree `leaf()` marks its leaves the same way (header nodes with bodies, headings, and `minified` sections are real structure and stay `gap=false`). The `gap` flag stays serde-skipped (internal/stat use only); `synthetic` was already in JSON. Tests: `gap_leaves_are_marked_gap_and_synthetic` in tier1, tier2, and tier3. No golden snapshots changed (text output shows neither flag).

104. **Kotlin/Rust nested-generics regex (2026-12-03, Round A):** The `fun` pattern (kotlin.toml) and the `impl` pattern (rust.toml) used `<[^>]*>` for the type-parameter list, which cannot span a nested generic — `fun <T : Comparable<T>> …` and `impl<I: Iterator<Item = String>> …` missed the profile entirely and fell back to the generic tier (the dataset's QuickSort.kt hit this: both generic `fun`s were generic-tier paragraphs). Both patterns now use `<(?:[^<>]|<[^<>]*>)*>` — one level of nesting, matching the fix's scope; deeper nesting still falls back. Tests: `kotlin_fun_with_nested_generics_is_section`, `rust_impl_with_nested_generics_is_section`.

105. **Clojure `ns` no longer has `eof_scope` (2026-12-03, Round A):** `namespace` in clojure.toml carried `eof_scope = true`, so the `ns` form got a whole-file range and swallowed both `defn`s as children. The flag is deleted from the `namespace` decl only — `compute_end` itself is untouched, and Perl's `package` keeps its `eof_scope` (correct there: a package really does scope to end of file). `ns` now ends at its own closing paren via the braces-style `brace_end`; the fixture's header comments still fold into it (range L1-4, not L3-4). Tests: `clojure_ns_does_not_swallow_defns` (the old `clojure_ns_contains_its_forms` still passes — kinds are still present, just no longer nested).

106. **PowerShell pipeline scriptblocks are sections (2026-12-03, Round A):** powershell.toml had no declaration for `| ForEach-Object { … }`. Added `foreach-object` decls for `ForEach-Object` and its `%` alias, plus `where-object` decls for the same-shaped `Where-Object` and its `?` alias (`?` is Where-Object's alias, not ForEach-Object's, so it gets its own kind rather than a mislabel). Every pattern requires the pipeline `|` and the opening `{`, so a bare command name with no block (`| ForEach-Object -Process $handler`) is not a section. Tests: `powershell_foreach_object_scriptblock_is_section` (four positive shapes + the bare-command negative).

107. **Gap/fill fold fixes (2026-12-03, Round B commit 1):** three `fill_top_level` defects, fixed identically in tier1 (`fill_top_level`) and tier2 (the inline gap loop in `outline_profile`) — the code is duplicated, noted, not refactored into shared code this round. (a) A blank-only gap no longer extends a section's start: the old fold used the blank line itself as the start (`unwrap_or(cursor)`), so every section after a blank gap started one line early (R16: `merge_sort.cpp`, `git-jump.sh`, the Swift extension at L2 not L3). (b) The trailing fold is gated on contiguity: a trailing comment-only gap folds into the last section only when its first comment line is immediately after the section's end; a separated trailing comment is its own `comment` leaf instead (gap leaves with comments shown, so the lines stay covered — the Swift extension no longer swallows its trailing commented-out test code, P1-3). A file with no sections at all now yields that leaf too, instead of an empty outline. (c) A shebang line counts as code in `gap_comment_line` (both tiers; same convention as `gap_leaf`'s description search, which never describes a section with a `#!` line), so it is never folded into the following section as a header line. (d) Comment-only gap fold direction is adjacency-aware: adjacent to the previous section's end (no blank between) and separated by a blank from the next → folds into the previous as trailer lines (P4-6: the Haskell `main` case, where `quicksort`'s trailing comment was attributed to `main`); adjacent to the next → folds into the next (unchanged); separated from both → folds into the next (unchanged, preserves the separator assertion in `show_comments_drops_annotations_and_comment_sections`). One known cosmetic leftover: a lone shebang run still gets kind `comment` from `gap_kind` (which classifies by line markers, not by `gap_comment_line`) — out of scope for this fix, ranges are correct. Tests: `blank_gap_does_not_extend_section_start`, `trailing_comments_do_not_extend_section_end`, `contiguous_trailing_comment_still_folds_into_section`, `shebang_counts_as_code_not_comment`, `comment_gap_adjacent_to_previous_folds_into_previous`, `comment_gap_adjacent_to_next_folds_into_next` (tier1 + tier2 mirrors). Three CLI assertions updated (`line_single…`, `line_outline_flags…`, `find_regex_literal…`) — they had encoded the blank-folded ranges (`L6-9 fn beta()`, `L3-5 def bar()`). 15 golden snapshots regenerated (start lines only, each moving from a blank line onto its own declaration line, reviewed); tree snapshots unchanged. E1/E5/E6 not re-run (no model change to the outline itself beyond ranges).

108. **Delimiter-only runs fold into neighbours (2026-12-03, Round B commit 2):** `gap_leaves` (tier1 and tier2) now treats a maximal non-blank run whose every line is delimiter-only as a fold, not a section: shared predicate `is_delimiter_only_line` in `rules.rs` (line-shape-based — closers `}`/`)`/`]` with an optional trailing `,`/`;`, and `} else {` / `} catch {` / `} finally {` / `} while (...);` with an optional `if (...)` / `(...)` condition; a real statement such as Python's `else:` and a closer carrying a trailing comment do NOT match). In a middle gap the run folds into the previous leaf in the gap as a trailer line, or is held for the next leaf as a header line; a gap holding only delimiter runs returns its span to the caller, which folds it into the previous section (trailer) or, with no previous section, into the next section (header). DELIBERATE DEVIATION from the plan's literal wording, recorded here for Jo/coordinator review: in the TRAILING gap (after the last section) a delimiter-only span is NOT folded into the last section — it stays one leaf. The last section already ends at its own closer (by construction in both tiers), so a trailing delimiter closes an enclosing construct or is stray noise, and folding it in would extend the section past its own closer — the same wrong-range class as P1-3, pinned by the existing `paren_group_declaration_ends_at_its_closer` test (the inner `if` must stay L13-15, not swallow `function f`'s `}` at L16). The plan's "keep one leaf when there is no neighbour" is applied here as "keep one leaf when there is no following neighbour to bound the fold". Verified on the dataset: `fs.js` at d1 goes from 3 bare-closer lines to 0. Tests: `delimiter_only_line_shapes`, `bare_closers_fold_into_neighbours` (tier1 + tier2 mirrors). No golden snapshots changed.

109. **String-span-aware gap merging (2026-12-03, Round B commit 2):** `gap_leaves` merges every run inside one multi-line string span into a single leaf, gated strictly on "inside one string span" (never on blank lines generally). Tier1 collects triple-quoted string node spans during `walk_tree` (`Walk.string_spans`, kind `string` only, text starting `"""` or `'''`); tier2 keys off the lexer's per-line string state (`LexedLine.in_string`, set when a multi-line string frame is open above the line, plus heredoc content lines) with spans derived in `string_spans()` (a maximal `in_string` run extended one line back to the opener line). The string check runs before the delimiter check in `gap_leaves`, so a delimiter-looking line inside a docstring cannot split it. Verified on the dataset: `defs_scan.py`'s module docstring goes from 21 sections to one leaf (L1-141). Tests: `module_docstring_is_one_leaf` (tier1 + tier2 mirrors, both comment modes). No golden snapshots changed.

110. **Boundary-aware split_sections (2026-12-03, Round B commit 3):** `split_sections` in `rules.rs` no longer cuts oversized leaves into near-equal arithmetic chunks with the chunk's first non-blank line as the description. (a) It never splits inside the leaf's leading comment block: the block end is computed from the lines (`comment_lines`, a language-agnostic block-comment-aware scan — `//`, `#`, `--`, `;`, `%`, `/* ... */`, `<!-- ... -->`; a line counts as comment only when it holds no code outside the comment), and the first boundary is at or after that end when feasible (a leading comment longer than `max_section_lines` cannot be kept whole — the split inside it is unavoidable, and the arithmetic fallback is used). (b) Split points prefer blank lines near the arithmetic end (within half a max chunk either way, nearest wins, ties to the earlier line; a blank on the chunk's first line is not a split point). (c) Part descriptions come from the first non-blank, non-comment, non-closer line of the chunk, falling back to the parent's declaration line for part 1 and to the chunk's first non-blank line otherwise. (d) The arithmetic midpoint stays the fallback, and the size cap holds (parts ≤ `max_section_lines`); chunk sizes are now recomputed from the remainder at each step (not the original grid) and the last part takes the rest, so the parts tile the leaf exactly even when a boundary moves. No `part k/n` labels are rendered in text output (deferred to Jo per plan decision 2) — only boundaries and descriptions changed. Verified on the dataset: `vsprintf.c` `pointer()` at d2 goes from part 1 titled `/*` and part 2 titled with a mid-comment line swallowing the whole body, to part 1 `L2393-2531` titled with the declaration and part 2 `L2532-2628` starting at the function body. Tests: `split_never_starts_inside_leading_doc_comment`, `split_prefers_blank_lines` (rules), `split_parts_never_start_inside_leading_doc_comment` (tier1); the existing `split_oversized_leaf_creates_parts` (320 identical lines, no boundaries) still passes via the fallback. No golden snapshots changed.

111. **Shared closing line belongs to the next sibling (2026-12-03, Round B commit 4):** fixes the pre-existing tier1 property failure from item 89 (seed still in `tests/property.proptest-regressions`, NOT deleted — the test now passes with it in place). When `}` and `impl` share one line, tree-sitter ends the struct on that line and starts the impl on it too, so the siblings overlap and `verify_tree` fails ("sibling sections overlap near L3"). A post-pass over the candidate list (`fix_shared_closing_lines`, in document order, after `walk_tree`, before `build_tree`) assigns the shared line to the LATER sibling: for each candidate, find the next candidate with the same parent; if it starts on the line this one ends, shrink the earlier candidate's `end_line` by one. Guards: only shrink when no descendant of the earlier candidate ends on the shared line (else the child would escape the parent); if a descendant does end there, push the later sibling's `start_line` up by one instead, guarded symmetrically by "no descendant of the later sibling starts on that line"; single-line candidates are never shrunk or pushed past their own range; if both guards fail, the tree is left alone for the existing fallback path. Applied at the candidate level, not in `node_end_line` (which is also read by comment/string span code that must keep the true node end). Tests: `shared_closing_line_belongs_to_next_sibling` (the task's 7-line input: struct L1-2, impl L3-7, `fn new` L4-6 still nested under the impl; plus the seed file's 8-line spelling: struct L1-2, impl L3-8) and the previously failing `mutated_inputs_keep_tier1_invariants`, which now passes. No golden snapshots changed.

112. **Anonymous functions are sections (2026-12-03, Round C commit 1):** `qualifies()` in tier1.rs now accepts, after the name+body check fails, a multi-line node whose kind is function-like (`function_definition`, `function_expression`, `arrow_function`, plus anonymous `function_declaration` such as `export default function() {}` — the plan lists the first three; `function_declaration` is the same shape, a named one still qualifies generically first and a bodyless one such as a TS overload signature has no body-like child, so the extension only fires for anonymous functions with bodies) and which `has_body_like`, using the node itself as the description node. Single-line policy (item 33) is preserved: the check sits after the single-line reject. Two guards against duplicates: a function whose direct parent is a `variable_declarator` (JS/TS `const f = () => {}`) or an R `binary_operator` (`f <- function() {}`) is already its parent's section via the override table, so the anonymous rule does not fire there — otherwise the declarator section would nest a second fn section. The parent context is threaded through `walk_tree`'s stack as the kinds of the node's named ancestors (root-to-parent order); `wrapper_child` receives the same chain so wrapper-range decisions see the same context. `kind_label` now maps `function_expression` / `arrow_function` to `fn` (they never became sections before, so no existing label changes). Tests: `anonymous_functions_are_sections` (Lua P1-2 case: outer `return function(` spans L4-9 with `inner` nested, no `code` leaf titled `return function(`; JS no-duplicate case; map callback; single-line arrow stays a `code` leaf). No golden snapshots changed.

113. **Parent-context rules: Python assignments, C declarations, enums, bodiless methods (2026-12-03, Round C commit 2):** `ExtraSection` gains three opt-in conditions, evaluated in `extra_match` against the ancestor chain `walk_tree` already traverses (threaded as named-ancestor kinds since commit 1; rules without a condition behave exactly as before). `when_not_inside_kind`: the rule never fires when any ancestor has one of the kinds — Python `assignment` (`name_field = "left"`, module + class-attribute contexts) never inside `function_definition`/`lambda`; C/C++ `declaration` (`name_field = "declarator"`, file scope) never inside `function_definition`/`lambda_expression`. `when_no_body`: the node must have no `body` field, or a body whose kind is not `block` — Java/C# bodiless `method_declaration` (interface/abstract, plus C# arrow-bodied, whose body kind is `arrow_expression_clause`). `require_semicolon`: the node's source text must end with `;` — a C declaration without one is tree-sitter's error recovery for a qualifier-only line (`noinline`, `static noinline_for_stack`) above a function definition; that stray node overlaps the function and must never become a section of its own. Rules added (overrides.toml): Python `assignment`; C/C++ `declaration` (label `decl` — `kind_label("declaration")` would be the empty string) and `enumerator`; Java `enum_constant` + bodiless `method_declaration`; C# `property_declaration` + bodiless `method_declaration`. **C PROTOTYPES ARE INCLUDED as sections (decision 8) — flag for Jo: a one-line rule change excludes them.** Guard (decision 9): `extra_name_node` now resolves a `name_field` through `plain_name_node`, which follows only transparent declarator wrappers (`pointer`/`array`/`function`/`parenthesized`/`init`/`reference` declarators, Java `variable_declarator`, `qualified_identifier` with last-identifier-wins) and returns `None` for subscript / attribute / tuple-pattern left-hand sides — so `arr[0] = 1`, `obj.attr = 2`, `a, b = 1, 2` are not sections. A second guard: a `declaration` defining a struct/union/enum type (`struct S { ... } s;`) is the type's section, not a variable section titled `} s;` (the declarator sits on the closing line). Single-line policy (item 33) is unchanged and locked by tests: a single-line method WITH a block body (`void f() {}`, `void O() {}`) is never a method section. Known limitations: (a) a single-line enum with several constants on one line (`enum E { A, B }`) yields duplicate sibling sections on that line — pre-existing for Rust variants since item 101, now the same for C/Java enums; multi-line enums are unaffected. (b) File-scope declarations with a trailing kernel attribute macro (`bool no_hash_pointers __ro_after_init;`, `... __initdata;`) stay `code` leaves: tree-sitter-c parses the macro as a separate expression statement and the declaration as MISSING `;`, so the semicolon guard rejects it — a grammar limitation, and the line stays covered. Tests: `python_module_and_class_assignments_are_sections`, `c_file_scope_declarations_are_sections` (incl. qualifier-line negatives and the struct-with-variable case), `bodiless_methods_enum_members_and_property_rules`. Three existing tier1 tests were adapted (their `x = 1` inputs are now `assignment` sections, so the gap-leaf fixtures use `print(1)` instead) and one CLI test's hardcoded spacing updated (`marker = 1` is now a depth-2 section, so its inlined line sits one level deeper). Golden snapshots regenerated (Python only: VERSION/MAX_ITEMS are now separate sections). Verified on the dataset: defs_scan.py d1 goes 47 → 64 top-level sections (+17, the P2-1 assignments).

114. **Qualifier-only lines join the function below (2026-12-03, Round C commit 3):** `attach_comment` step 0 is generalised: in C/C++ only, it now walks upward over qualifier-only / declaration-continuation lines immediately above the candidate (`static`, `extern`, `inline`, `__inline`, `__inline__`, `noinline`, `__noinline`, `noinline_for_stack`, `__init`, `__exit` — a conservative allowlist; a line counts only when EVERY whitespace-separated token is in it, so a real declaration never matches) and extends the candidate's range to the first such line, then lets step 1's comment walk continue above them. `attach_comment` and `build_tree` take the language for the gate. This fixes P4-5 on vsprintf.c: the `noinline` lines (L80, L151) no longer form `code` leaves of their own, and `format_decode` starts at its doc-comment line (L2662, not L2684) with the comment attached. Bare type words (`void`, `unsigned long long`) are deliberately NOT in the allowlist — the observed parses already include those lines in the function node itself (`static void` at L319 was already inside `put_dec_full4`). The derive/attribute walk is unchanged and the item-101 trailing-comment guard (step 1 `start_col` check) is untouched. Tests: `qualifier_lines_join_the_function_below`. No golden snapshots changed.
115. **Haskell same-binding clauses merge into one section (2026-12-03, Round C commit 3):** a section-level pass (`merge_haskell_binds`, after gap filling, before post-processing, gated to Haskell) merges adjacent `fn` sections with the same binding name (first token of the description) and absorbs a `code` gap leaf whose every declaration-like line belongs to the neighbouring `fn` section's binding — extending its start (held leaves join the following section) or its end. Blank lines and Haskell comment lines (`--`, `{-`) never veto an absorption, but a leaf with no declaration-like line is never absorbed, and a leaf is never absorbed backwards across a held leaf (that would overlap it). DEVIATION FROM THE PLAN'S WORDING, recorded here: the plan says "merge adjacent candidates ... gated to Haskell `bind` nodes", but in tree-sitter-haskell 0.24.1 the pattern-matching equations are `function` nodes, not `bind` nodes (`bind` is only `name = expr`), and the signature plus the single-line equations never become candidates at all (no body / single-line) — so a candidate-level merge of `bind` nodes would be a no-op on the actual finding. The merge therefore runs on sections after gap filling, where the signature + single-line clauses exist as a gap leaf to absorb; the merged section keeps the qualifying clause's description (not the signature line). Verified on the dataset: QuickSort.hs `quicksort` is now one section L6-12 (was a L6-9 gap leaf plus an L10-12 fn section) and `main` starts at L14, its trailing comment folded into `quicksort`. Erlang is untouched (one section per `function_clause`, as its test asserts). Tests: `haskell_same_binding_clauses_merge_into_one_section` (top-level + nested `where`-clause clauses). No golden snapshots changed.

116. **Members populated for imports, gap leaves, merge groups (2026-12-03, Round C commit 4):** the Round A `Section.members` field is now filled everywhere it was left empty. `fill_top_level` (tier1) records one member per import node in each `imports` group (line, first-line text, kind `import` — the node ranges were already collected in `top_imports`). `gap_leaf` (tier1 and tier2) records one member per declaration-like line in the run: every non-blank line that is not a folded-in comment line (in comments-dropped mode a comment line never describes the leaf, per the description search) and not a shebang line; a comment line kept in show-comments mode is a member with kind `comment`, other lines carry the leaf's kind. Tier3's `finalize_one` does the same for its gap leaves over their own lines (leading block-comment span plus line markers as the comment predicate, mirroring its description search). Merge groups were already populated in Round A (`merge_sections` in rules.rs, test `merge_tiny_runs_populates_members`) — nothing to do there. Members are recoverable data only: no renderer changes, default text/tree output is byte-identical (golden snapshots unchanged). Tests: `imports_group_lists_each_member`, `gap_leaf_lists_one_member_per_line` (tier1, tier2, tier3).

117. **Synthetic wrapper parents (2026-12-03, Round D commit 1):** `walk_tree` (tier1.rs) now materialises named non-qualifying nodes as synthetic wrapper parents (`synthetic=true`, kind = the short label, range = the node's range, description = its first line), so qualifying descendants nest under the wrapper instead of promoting to the grandparent. Allowlist (`is_structural_wrapper_kind`): control-flow statement/expression forms (`if`/`else`/`for`/`while`/`do`/`switch`/`try`/`catch`/`finally`/`with`/`unless`/`until`/`select`/`match`/`loop`, incl. Ruby bare-keyword forms), object/table/composite/array literals, `call_expression`/`function_call`/`method_invocation`, `closure_expression`/`lambda_expression`. A wrapper must span ≥ 2 lines (a single-line node cannot parent a multi-line section). Deliberate exclusions: `assignment_expression` (the assigned function's own description already carries the assignment text; a wrapper on the same line would duplicate it in the compressed display); body containers (`block`, `statement_block`, `class_body`, `declaration_list`, … — transparent, the enclosing section is the parent); `is_wrapper_kind` nodes (decorators/templates/exports — the pending-range mechanism owns them); bare `call` (Elixir/Ruby: the kind is too broad — in Elixir it covers `@doc`/`@moduledoc` attributes, `def`s and control-flow macros alike, and the first version of this commit turned the `@doc` heredocs into spurious `call` children of the Parser module, breaking `tier1_finds_the_expected_sections`; distinguishing them needs target-aware, grammar-specific logic, out of scope). `Section` gains `skipped: Vec<String>` (serde-skip-if-empty): the kind labels of the wrapper ancestors between a section and its nearest non-wrapper ancestor, outermost first (e.g. `["if", "else"]`); populated in `build_tree` by walking candidate parent pointers, and propagated to split parts in `split_sections` (a part under a wrapper records the wrapper too). `Section::is_wrapper_link` (model) is the shared collapse predicate for the renderers (commit 3): exactly one child AND (synthetic OR kind `code`/`text` — the latter is a tier-3 grouping header; no tier-1/2 declaration uses those kinds, and gap leaves / split parts / merged groups are childless). DECISION (plan §3 Round D): `sections_by_depth` and `hidden_descendants` count STRUCTURAL depth (tree position, wrappers included); display depth is a rendering view only, computed from the tree. A stored `structural_depth` field was not added — it would be a copy of tree position and could drift. Tests: `js_if_branch_functions_nest_under_branch_wrappers` (fs.js P3-1: exactly one splitRoot per branch, distinct parents, `skipped` recorded), `js_object_literal_members_nest_under_object`, `js_object_define_properties_pairs_nest` (os.js #7: EOL/devNull nest under call › object), `lua_anonymous_functions_nest_without_parameter_sections` (verify-holds), `control_flow_wrappers_appear_in_function_bodies` (R17: TS for/for/if chain, PHP if/foreach, C++ if; `-d1` unchanged — no wrapper at top level). BLOCKED (reported, not improvised past): the Julia R17 case. Julia is profile-only (`language_for("julia")` is `None`, no tree-sitter grammar is linked), so tier-1 wrappers cannot apply; `quick_sort.jl` through tier 2 still shows no depth-2 children. Fixing it needs a Julia grammar, profile control-flow declarations, or tier-2 wrapper support — all out of Round D scope. Golden snapshots regenerated (8 numbered: rust/python/javascript/go/java/php/scala/lua — pure additions of wrapper lines, e.g. `if self.pos >= self.src.len() {` under `next_token`; 1 tree: python `if __name__` now renders L43, the declaration line only, per the tree leaf convention for `if` kinds). Verified on the dataset: fs.js splitRoot/nextPart nest under their `if`/`else` branches (no more duplicate top-level entries), os.js EOL/devNull nest under `ObjectDefineProperties › object`, bubble_sort.ts gains the outer `for` as a depth-2 child while `-d1` is byte-identical.

118. **Tier3: indent context across blank lines; KDoc walk (2026-12-03, Round D commit 2):** `effective_indents` now also returns the spans of multi-line block comments (0-based inclusive) and takes the language. `carries_indent_across_blanks` gates the blank-line behaviour to `yaml` only (indent-structured data; a blank line there is a visual separator). For a gated language, a blank line outside a block comment takes the indent of the following non-blank line (0 at EOF); a blank inside a block comment keeps the block base indent. `build_content` merges a paragraph with the following paragraph when the following paragraph's first line is strictly more indented than the merged paragraph's first line, so the indent tree does not break at a visual blank line; same-indent paragraphs never merge (top-level keys stay siblings). `build_indent`'s driver skips blank lines before each `indent_step` call (a blank belongs to no section — `verify_tree` allows a blank to be covered 0 times), and `indent_step` trims prefix/leaf/body ends to the last non-blank line. The KDoc fix is UNGATED: block-comment spans are threaded through `build_top_level`/`build_heading`/`build_content`/`build_paragraph`/`build_indent`/`indent_step`, and the header walk treats in-block lines as comment lines, so a KDoc block folds into the declaration below it (a blank line still stops the walk unless it lies inside the block span). Tests: `yaml_steps_nest_across_blank_line` (docs.yml shape: 2 uses lines form one leaf, 2 named steps are headers, all under `steps:`), `yaml_top_level_keys_stay_separate`, `markdown_paragraphs_stay_separate_across_blank_lines` (gate negative — prose paragraphing is load-bearing), `kdoc_block_folds_into_declaration`; tier2 verify-holds `powershell_scriptblock_if_nests_at_depth_three` (asd.ps1 L296 chain) and `kotlin_partition_body_under_partition`. Verified on the dataset: docs.yml `jobs:` > `docs:` > `steps:` > all 5 steps (2 uses + Generate docs/lintdoc/linterrcodes) at depth 4; `-d1` unchanged (4 top-level keys). No golden snapshots changed (the yaml fixture has no blank-separated indent tree). Deviation from the plan's compressed-path example, recorded here: in the real docs.yml `docs` has 3 children and `steps` has 5, so neither is a single-child link and the four-part path `jobs › docs › steps › Generate docs` does not collapse there — it appears only on a minimal YAML file where every link is single-child (commit 3's test).

119. **Renderers: compressed-path display for wrapper chains (2026-12-03, Round D commit 3):** ONE shared promotion rule, `Section::is_wrapper_link` (item 117): a section with exactly one child that is synthetic or kind `code`/`text` collapses into its child at display time. Both renderers resolve chains the same way — `resolve_link`/`chain_prefix` in output.rs, link-resolution at the top of `build_section_node` in tree.rs — so they agree on parent chains (a test asserts it for the fs.js if/else splitRoot case). A compressed row shows the chain joined by ` › `, the range of the chain head (outermost wrapper), at the head's display depth; a link never consumes a depth level, so a deep chain still shows at `-d1`. Same-line dedupe: a wrapper whose `start_line` equals its child's (the proxy for the description line — both descriptions come from that line) contributes no part to the join, so `ObjectDefineProperties(fs, {` appears once, not twice (dedupe is keyed by line, not text, so two different lines that read the same are not wrongly dropped). Text output stays label-free (item 94): the path is the nodes' own descriptions. The two renderers' title text may differ per pre-existing convention (the tree paraphrases `if` conditions — `isWindows`, `else` — the text renderer uses the raw description). `assign_inline_lines` follows links too (display depth, head range, head's own declaration line for ordering; keyed by the rendered section's address, matching what `render_sections` looks up) — a wrapper's own declaration line may still print as an inline code line under a compressed row when the requested range includes it (cosmetic duplication with the prefix; the line is requested, so it is not dropped). JSON (`prune_for_json`) shows the TRUE tree, no compression. The `--structural-depth` / `--show-wrappers` flag exposing the full tree is NOT built (follow-up): `--json` already shows the uncompressed tree. Tests: `text_compressed_path_collapses_wrapper_chains`, `renderers_agree_on_parent_chains_for_if_chains`, `text_compressed_path_for_minimal_yaml_chain`, `tree_compressed_path_for_minimal_yaml_chain`; the existing `text_header_and_depth_folding` was updated (a single-child `code` chain now shows its child at depth 2 as a compressed path). Golden snapshots regenerated (python: `while True: › if tok is None:`; yaml: `app: › name: rrg-demo`, `timeouts: › connect: 5`, `features: › - outlines`, `logging: › level: info`). Verified on the dataset vs the Round D start (670d4d1): `-d1` identical for lua/php/cpp/kt/ps1/clj/bubble_sort/jl; fs.js -d1 drops 166 → 149 (duplicate splitRoot/nextPart and promoted getters now nest under their `if`/object wrappers); os.js 34 → 32 (EOL/devNull nest under `ObjectDefineProperties`); docs.yml 7 → 4 (the 3 severed named steps now nest at depth 4; `on:` and `jobs:` compress to single-child chains). Deviation from the plan's example, recorded here: in the real docs.yml the four-part path does not collapse (docs/steps have several children); it appears only on a minimal YAML file (commit 3's test).

120. **Round E regression-suite consolidation (2026-12-03):** audit of the suite against the Round A–D briefs found every named regression test present and passing; two dataset findings had no dedicated test and gained one each, with fixtures (repo convention: `fixtures/<lang>/` at the repo root — the plan's `tests/fixtures/` path does not exist in this repo). `ruby_top_level_if_block_is_one_wrapper` (fixture `fixtures/ruby/top_level_if.rb`, the quicksort.rb shape): the top-level `if $0 == __FILE__` block is one synthetic `if` wrapper L10–15 and the bare statement inside it is not a section (finding #29). `swift_extension_does_not_swallow_trailing_commented_code` (fixture `fixtures/swift/extension_trailing_comment.swift`, the QuickSort.swift shape): the extension ends at its closing brace L1–7 and the trailing commented-out code is its own `comment` leaf L9–14 (finding #37, P1-3 mechanism). Full suite after the additions: 173 lib + 45 CLI + 4 property + 2 snapshot, zero warnings.
121. **Single-line declarations are recoverable members (2026-12-03, pre-freeze Check 1):** a single-line function is still not a section (spec item 33), but it is now identifiable internally as a function. `walk_tree` records every node that `qualifies()` rejects only for the single-line policy — generic name+body, an override-table extra rule, or the anonymous-function rule — as a `SingleLineDecl` (line, kind label, parent candidate). The identity is carried as a member with the declaration kind: on the covering gap leaf for top-level declarations (`gap_leaf` consults a line→kind map, so `func main()` on one line gets a member of kind `fn`), and on the parent section for nested ones (`build_tree` attaches them, so a single-line method inside an `impl` is a member of the impl with kind `fn`). Previously the nested case was completely invisible — not a section, gap leaf, or member. The section kind stays `code` (a gap leaf) and no renderer changes, so default text/tree output is byte-identical (golden snapshots unchanged). The contract for the future compact definition view: collect functions from sections (kind `fn`/`method`/…) AND from members (kind `fn`/`method`/…); length is a presentation criterion, not a structural one. Tier 2/3 do not record single-line declarations (no tree-sitter node kinds there) — a known gap, see LIMITATIONS.md. Tests: `single_line_declarations_are_recoverable_members`.

122. **Precise byte spans on sections (2026-12-03, pre-freeze Check 2):** `Section` gains `start_byte` / `end_byte` (`Option<usize>`, omitted from JSON when unknown), populated in tier 1 `build_tree` from the candidate node's span. Line ranges are display coordinates and cannot both be complete when two sections share a boundary line; the byte span is the authoritative source span and never overlaps between siblings. Verified on the `}impl` input: the struct's line range is still L1-2 (its closing `}` on L3 is excluded from the display range) but its byte span is 0-21, exactly `struct S {\n f: i32,\n}`, and the impl's is 21-67, starting at `impl` — adjacent, non-overlapping, both complete. Profile/generic tiers, gap leaves and import groups leave the fields unset (`None`); their spans are line-derived only. RECOMMENDATION (not implemented — needs a design decision, not a patch): the full fix is to carry byte spans everywhere a node exists, validate sibling overlap on byte spans instead of line ranges, and let adjacent siblings share a boundary line in the line ranges — i.e. treat line-overlap at a shared boundary as legitimate, distinct from real source-span overlap. That requires touching `verify_tree`, the gap-filling that assumes non-overlapping line ranges, and the `line`/`find` inline attachment that keys on line ranges. Until then, `fix_shared_closing_lines` (item 111) stays as the display-range behaviour, and the byte span is the recovery path for exact source extraction. Tests: `shared_line_sections_have_complete_byte_spans`.

123. **Degraded-parsing visibility in JSON (2026-12-03, pre-freeze Check 3):** downstream consumers (PREX) can now determine all four facts from the JSON outline. Which tier produced it: `tier` (already present, top-level and in stats). Whether fallback parsing occurred: `fallback_reason` on `FileOutline`, threaded from `Tier1Outcome.fallback_reason` (tier-1 health-check reasons `error-share` / `no-sections` / `parse-timeout-or-no-grammar`), from explicit `--tier` requests that could not be satisfied (`no-grammar` / `no-profile`), and from a tier panic (`tier-panic`); `None` (key omitted) when the tier is the intended one for the language — generic for a language with no grammar/profile is not a fallback. Whether the structure may be incomplete: `degraded: true`, computed in `render_outline_json` as fallback-reason present OR `stats.error_region_lines > 0`. Whether a requested language is unsupported: `lang_unknown: true`, from `Detected.kind == LangKind::Unknown` (previously detected and dropped); an explicit `--lang` for an unknown name also notes it on stderr (`rrg: note: language 'klingon' is not recognized`), while auto-detection stays silent. Ordinary text output is unchanged (no new header fields); the new keys are omitted from JSON when absent/false. Tests: `json_carries_fallback_and_unknown_language` (CLI: normal file has none of the keys; unknown `--lang` flags and notes; `--tier treesitter` on YAML gives `no-grammar` + `degraded`).

124. **Iterative Drop for Section (2026-12-03, Windows stack-overflow fix):** `Section` has a manual `Drop` that drains children onto an explicit heap stack instead of the derived recursive destructor. A 10,000-deep tree dropped through the derived `Drop` recursed once per nesting level through `children` and overflowed a 1 MiB thread (Windows `STATUS_STACK_OVERFLOW`, `0xc00000fd`, in the tier-1/tier-3 10,000-level tests) — at destruction time, after construction, traversal and validation had all completed on the same stack. The defect is pre-existing, not a structural-reliability regression: the same overflow reproduces at `6e73c81` on a 1 MiB thread, at the same stage. The fix keeps destruction O(1) in stack: a node whose children were drained drops shallowly (its own `Drop` then runs on an empty `children` vec and returns at once); `members`/`skipped` are flat vecs of leaves and never recurse. The same fix also covers the other destruction sites that drop subtrees wholesale (`prune_for_json`'s `s.children = Vec::new()`, `rules.rs` splits). The tree-view `flatten_node` recursion is out of scope: its depth is bounded by the requested render depth (default 1), not by source depth. Tests: `ten_thousand_level_indentation_drops_on_a_small_stack` (tier 3) and `ten_thousand_level_nesting_drops_on_a_small_stack` (tier 1) run the full 10,000-deep body, including the drop, on a 1 MiB thread.

125. **Windows test portability (2026-12-03, Windows validation round 2):** three test-portability defects, all in tests, no production output changed. (a) Golden snapshots compared byte-for-byte against LF output, but a Windows checkout with `core.autocrlf=true` converts the LF golden files to CRLF; the diff helper hid it (`str::lines()` strips a trailing CR). The comparator now normalizes CRLF to LF on both sides before comparing (only the CR of a CRLF pair; indentation, trailing spaces and all other bytes still compare exactly), and `.gitattributes` pins `fixtures/**/expected.txt` and `fixtures/**/expected-tree.txt` to LF on checkout as the backstop. The diff now splits on `\n` without stripping CR, escapes CR as `\r` and tabs as `\t`, and marks trailing whitespace explicitly. No golden file was regenerated. (b) `find_regex_literal_folder_and_no_match` asserted `sub/a.py` with a hardcoded `/`; the expected tail is now built with `std::path::MAIN_SEPARATOR` — the check is unchanged on every platform. (c) A Windows + Linux CI matrix (`.github/workflows/test.yml`) runs `cargo test --all` on `ubuntu-latest` and `windows-latest` on every push and pull request. CRLF input handling itself is unchanged (inline `crlf_and_bom_outline_cleanly` and friends still cover it). Tests: the snapshot suite passes with a CRLF golden file in place; the diff shows `[trailing-ws:N]` on a trailing-whitespace line.

126. **`--comments` appends the comment outline (2026-12-05, `feature/comments-outline`):** Jo: the rrg CLI lacked the comment outline gev already had; add it first, then compare to codecore/codegos. Decisions (Jo, 2026-12-05): (1) a flag `--comments` on the outline command (`rrg --comments <file>`), not a subcommand; (2) depth/nesting needed, matching the TUI — gev's combined rule (physical depth dominates, indent ties, numbered labels), with the technical move left to Hana: `nest()` + helpers (`container_path`, `frame_closes`, `numbered_level`, `effective_indent`, `candidate_section`) moved from `tui/src/comments.rs` into the library as `src/extract/nest.rs` (re-exported from `src/extract/mod.rs`), with their 10 unit tests moved along; gev's `comments::build` now calls `rrg::extract::nest` and the TUI keeps only the `build()`-level test (`unsupported_language_carries_the_flag_through`); (3) unassociated code is NOT shown — the section prints comments only, no footer, no interleaved rows, no `unassociated_code` in JSON; (4) unsupported language prints a stderr notice (`comments: no comment profile for <lang> — not supported yet`), an empty comment section, exit 0; (5) multiple files supported — each file gets its own `comments:` section; (6) no stats — Module C is not used, no percentages/counts anywhere; (7) hybrid view — the flag does NOT replace the structural outline; it appends the comment outline after it as its own separate section (never interleaved into the structural tree); (8) Markdown routes to the Markdown engine — `.md` files use their heading outline for the comment section (generic tier `heading` sections re-kindled as `comment`, prose leaves dropped), never the unsupported notice. Defaults for unanswered questions: thin files print whatever candidates exist (0–2 included; the TUI's ≥3 gate stays TUI-only); titles are Module B's as-is (first sentence, ≤80 chars). Implementation: `OutlineOpts.comments` (top-level-only, like `--json`); `comment_sections()` in `cli.rs` (Module B via joined normalized lines + `SourceInput`, Markdown via heading filter); renderers in `output.rs` (`render_comments_text`, `comments` field in `render_outline_json` — `Some` only when the flag is on, so flag-off JSON is byte-identical) and `tree.rs` (`render_comments_tree`, a simple branch tree without statement expansion or `#region` grouping); `--max-tokens` depth reduction applies to the structural outline only, the comment section renders at the resulting depth. Verified on the live files: pp.ps1 391 comment sections (full depth), dsa.ps1 208, asd.ps1 29, `src/model.rs` 72, `comment_scan.py` 24. **421-vs-391 resolved:** Module B and the Python prototype agree exactly on the current local pp.ps1 (2,570 lines, Dec 2) — 391 sections, identical start lines and titles on all 391 rows (the prototype's 392nd row is its `section (391)` summary line, not a section); the 421 in the port commit (42181e6) was measured on a different pp.ps1 (the file as it existed when Ether ran the port). Range END lines differ for most rows (143/391 identical) because the CLI uses `nest()` display spans (header → just before the next non-descendant) while the prototype uses association ranges — an intended semantic difference, not a bug. Tests: 4 CLI unit (`comments_numbered_labels_nest`, `comments_unsupported_language_notice_and_empty_section`, `comments_markdown_uses_headings`, `comments_python_docstring_is_not_a_candidate`), 3 output (`comments_text_*`, `json_comments_field_present_only_when_asked`), 1 tree (`comments_tree_renders_simple_branch_tree`), 9 CLI integration (`comments_flag_appends_comment_section_after_structure`, `comments_flag_off_has_no_comment_section`, `comments_json_carries_comment_sections_and_absent_when_off`, `comments_unsupported_language_notice_exit_0`, `comments_multiple_files_each_get_a_section`, `comments_tree_mode_renders_comment_tree`, `comments_markdown_uses_headings`, `comments_empty_and_comment_only_files`, `comments_crlf_file_keeps_line_numbers`). Full suite: 213 lib + 55 CLI + 9 extraction_comments + 3 extraction_stats + 4 property + 2 snapshots, 0 failures; tui 303 lib + 7 main pass, golden 1 pass / 1 fail — the pre-existing stale pp.ps1 golden (`golden_dump_outputs`, actual L481 vs golden L556), unchanged, not regenerated.
