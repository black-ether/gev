# Branch inventory, baseline verification, and integration notes

## Baseline and tree-hash verification

This branch is based on the GitHub snapshot commit

```
c5f1683d6a7e9edb69c6c181cf5967bec8c50c18
"rrg: snapshot - member declarations are sections (local 6e73c81)"
```

Jojo's local commit `6e73c81` is not an object in this clone, so
direct commit comparison is impossible. The verifiable bridge is
the **tree hash**:

```
git rev-parse c5f1683^{tree}
= c5448d5ae6cb9f0d18197b9bb94d4cacde898ba0
```

Jojo or Hana can run `git rev-parse 6e73c81^{tree}` in the local
repository and compare. **What this proves:** if the two tree hashes
are equal, the two commits contain byte-identical source trees —
every file, every byte — so this branch's baseline is exactly the
tree Hana's `fix/structural-reliability` is based on. **What it does
not prove:** anything about commit metadata or history (author,
dates, message, parentage), which are known to differ — c5f1683 is
a snapshot commit created for the GitHub remote. Tree equality is
the property that matters for merging: identical trees mean the
branch diffs apply against the same file contents.

## Modified pre-existing files vs newly created files

Against the baseline (`git diff --name-status c5f1683 HEAD`):
**112 files added, exactly 1 pre-existing file modified.**

### Modified pre-existing files (complete list)

| File | Change |
| --- | --- |
| `src/lib.rs` | One line added: `pub mod extract;` |

That is the only touch to any pre-existing file. `Cargo.toml` and
`Cargo.lock` are byte-identical to the baseline (no new
dependencies); no parser, rendering, CLI, or `Section` code was
modified.

### Newly created files (by area)

- `src/extract/` — `mod.rs`, `common.rs`, `markdown.rs`,
  `comments.rs`, `stats.rs`, `cli.rs` (the modules; 6 files).
- `tests/extraction_markdown.rs`, `tests/extraction_comments.rs`,
  `tests/extraction_stats.rs`, `tests/extraction_cli.rs`.
- `fixtures/extraction/` — 43 fixture files across `markdown/`
  (8), `comments/` (22), `cli/` (13) — supplied-prototype copies
  prefixed `supplied-`, plus authored edge fixtures.
- `examples/extraction_probe.rs` — validation harness (an example,
  not an rrg command).
- `docs/extraction/` — `README.md`, `COMPATIBILITY.md`,
  `DEFS-REVIEW.md`, `PERFORMANCE.md`, this file.
- `reference/python-prototypes/` + `reference/PROVENANCE.md` — the
  preserved Python reference implementations and fixtures, as
  supplied by Jojo on 2026-12-03.

## Commits on this branch

| Commit | Content |
| --- | --- |
| `6cfcbfc` | chore: preserve Python extraction prototypes |
| `7a1d110` | feat: add Markdown extraction module |
| `78c4d64` | feat: add logical comment extraction module |
| `9e079b6` | feat: add comment statistics module |
| `046a708` | feat: add CLI structure extraction module |
| _(docs commits)_ | definition-scanner assessment; compatibility / performance / integration docs |

The branch has **not** been pushed.

## Proposed integration points (for Jojo to direct later)

None of these are implemented; the modules were kept independent on
purpose.

1. **Adapter to the corrected structural representation.** The
   modules' 1-based inclusive `LineRange`s already match rrg's
   coordinate convention. A thin adapter can map Markdown headings,
   comment section candidates, and CLI records onto Hana's corrected
   representation as *evidence attached to* structural sections,
   without the extractors constructing or mutating that hierarchy.
2. **Markdown outlines for README-class files** in the unified
   navigation tool: `extract_markdown` supplies the complete
   hierarchy; the suggested initial level is a view choice the
   caller owns.
3. **Comment sections as a sibling outline**: Module B deliberately
   exposes candidates only. The hybrid code/comment hierarchy should
   be built by the integration layer once Hana's representation is
   final — that is the natural place for the dedent/association
   policy to be revisited with real structural data available.
4. **Statistics as a signal, not a switch**: Module C's distribution
   and marker counts can inform outline-kind selection later; no
   threshold is defined here, deliberately.
5. **CLI records for PREX-style navigation**: Module D's
   observed/heuristic evidence field lets a consumer weight
   declarative registrations above dispatch inferences.

## Remaining limitations

- Module B's lexer is a per-language-profile state machine, not a
  full parser: sufficiently exotic string/heredoc nesting can still
  misclassify a line. Comment-like text inside PowerShell
  here-strings and shell/Ruby/Perl/PHP heredocs is handled; Julia
  `#=` block comments and Matlab `%{` blocks are handled by profile;
  languages outside the profile set report `supported: false`
  rather than guessing.
- Module C matches `comment_pct.py`'s convention; a live tokei
  cross-check could not be run in this environment (tokei is not
  installed), so aggregate parity with tokei rests on the shared
  documented convention plus hand counts.
- Module D inherits the prototypes' scope limits (documented in
  `coverage_notes` on every result): dynamic registration is
  undetectable, multi-line calls contribute only their opening line,
  clap builder `.long(...)` chains and `.alias(...)` declarations
  are not followed/extracted, FlagSet variables are tracked per
  file only.
- The definition scanner was reviewed, not ported
  (`DEFS-REVIEW.md`): local variables/constants and PowerShell
  details remain the known gaps if definition summaries are wanted
  later.
- The pp.ps1 real-world comparison used the copy in Jojo's
  PowerPath checkout at the time of the work; the prototypes'
  preserved reference outputs (`pp-comment-sections.txt`,
  `pp-comment-tree.txt`, 391 sections) describe an older pp.ps1 and
  were used as provenance, not as the comparison target.
