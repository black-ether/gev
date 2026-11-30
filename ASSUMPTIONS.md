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
24. **Text layout.** The left part (`indent + [id] + kind +
    description`) is padded to 46 columns before the `L…` range;
    longer lines get one space. Comment renders as `   // …`
    regardless of language. A closed downstream pipe (`rrg … | head`)
    exits quietly with 0 instead of panicking on EPIPE.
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
