# PowerShell root-outline experiment

Branch: `experiment/powershell-root-outline` (from committed HEAD `45bd7b0`,
"fix: Windows build — portable symlink-loop guard").
Date: 2026-11-30 (CST). Test target: Jo's `pp.ps1` (PowerPath), repo version
from `black-ether/powerpath` `main` @ `7f3a844`, 2,566 lines, 171,087 bytes,
blob SHA verified; the local copy `~/workspace/pp-report/pp.ps1` (2,565 lines)
gives identical counts on every tool.

## Reproduced counts (depth 1 / root level)

| Tool | Command | Output lines | Sections/entries |
|------|---------|-------------|------------------|
| rrg (before) | `./target/release/rrg .tmp/fetch/powerpath/pp.ps1` | 442 | 441 sections + header |
| rrg (after, this branch) | same command | **28** | **27 sections + header** |
| codegos (main binary) | `~/go/bin/codegos .tmp/fetch/powerpath/pp.ps1` | 16 | 14 entries + header + blank line |
| codecore (local binary) | `~/go/bin/codecore .tmp/fetch/powerpath/pp.ps1` | 32 | 32 lines, exact match with Jo's number |

Jo's numbers (rrg 441, codegos 14, codecore 32) are the section/entry counts
excluding header/blank lines, and all three reproduce exactly. Notes on depth:
codecore's default depth is per-language (0 for PowerShell); codecore
`--depth 1` gives 98 lines, so Jo's "root level" is codecore's default, not
`--depth 1`. rrg's default depth is 1. Raw outputs are in
`results/powershell-root-outline/`: `rrg-local-pp.txt`,
`codegos-local-pp.txt`, `codecore-local-pp.txt`, `codecore-local-pp-d1.txt`,
plus the repo-version runs and the profile attempts
(`rrg-profile-d1.txt` … `rrg-profile-d4.txt`, `rrg-profile-d2lvl.txt`).

## How codegos does it

codegos is a comment navigator, not a structure outline. Its PowerShell
comment extraction lives in `extractPowerShellComments`
(`.tmp/fetch/codegos-experimental/main.go:453–580`, branch
`experiment/comment-hierarchy` of `black-ether/codegos`): a lightweight
scanner for `#` line comments and `<# #>` block comments (nesting supported),
string-aware (backtick escapes in `"`, `''` in `'`), here-string-aware
(`@"`/`@'`, body never scanned). It extracts ONLY comments whose opening
marker is first non-whitespace on a line ("standalone comments"); inline
comments are ignored, and consecutive standalone comments at the same
indentation form one heading. The main branch builds a flat indentation
tree — all 14 standalone comments sit at indent 0, so there are 14 roots
(recorded in the fetched tree's `experiment/raw/baseline-root.txt`).
The experimental branch's `buildTree` (`main.go:601–676`) additionally pairs
`#region`/`#endregion` directives LIFO ("pair first so an unfinished region
cannot swallow the rest of the file"); a paired opener establishes a floor
depth until its close, interior comments nest by indentation, and unpaired
endregions are skipped — giving 5 roots
(`experiment/raw/experimental-root.txt`). So Jo's "14" is the main-branch
codegos; the experimental branch gives 5. The 14 entries are the author's
own section markers: the file header block, `#region T1|0.2 Initial Setup`,
`#1. Import required modules`, `#2. Initialize global and script variables`,
`#endregion`, `#region T1|0.3 Configuration`, `#0.1| Set Configuration
Variables`, `#0.2 Check for Configuration File (Validation)`, `#Prepare
Default Configuration Object (Setup)#Config`, `#0.3| Set Configuration`,
`#endregion`, `#region T1|1 Parameter Handling`, `#endregion`, and
`#T1|2 Main Command Processing`.

## How codecore does it

codecore folds by brackets. PowerShell is routed to the braces parser
(`fold.go:84` in `~/workspace/codecore`); `parseBraces` + `scanBraces`
(`fold_braces.go`) make every code line a node at the current bracket depth,
a line whose opener stays open past end-of-line becomes a block header whose
body nests under it, and comment-only and blank lines emit nothing.
Strings and comments are skipped by a PowerShell-aware scanner (`<# #>`,
`#`, `@"`/`@'` here-strings, backtick escapes, `''` escaped quotes). The 32
depth-0 lines are the top-level statements plus the `param(` header (L21,
"… (38 more)") and the `switch {` header (L192, "… (1381 more)"): each
`Write-Debug` line, each assignment, and each `if` header is its own line;
the giant switch collapses to one line. The fetched experimental branch
(`experimental-retrieval`) `fold_braces.go` differs from the local copy only
in JS/TS template-literal handling plus a `SourceEnd` recording refactor
(`closeBraceFrame` helper); the PowerShell logic is identical, so the local
binary's 32-line output stands for the experimental branch too
(`main.go`/`outline.go` differ only in retrieval flags).

## rrg diagnosis

`.ps1`/`.psm1`/`.psd1` were absent from rrg's `detect.rs` extension table, so
`detect_with_content` fell to `sniff_content`, which finds ≥2 `word:` lines
in the first 30 and returns yaml:

```rust
// src/detect.rs, sniff_content (pre-change behaviour)
let mut key_lines = 0;
for line in content.lines().take(30) {
    let t = line.trim_start();
    if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
        continue;
    }
    // `word:` or `word-word:` at line start.
    // ...
    if seen_colon {
        key_lines += 1;
        if key_lines >= 2 {
            return detected("yaml", LangKind::ProfileOnly);
        }
    }
}
```

The `<#` header block's plain-text lines `File: PowerPath.ps1` (L2) and
`Purpose: A script...` (L3) are exactly two `word:` lines, so pp.ps1 was
misdetected as yaml. With no `powershell.toml` profile (17 profiles in
`profiles/`) and no tree-sitter-powershell grammar linked (21 grammars in
`Cargo.toml`, none PowerShell), the file fell to tier 3, the generic
fallback — and the generic tier has no brace awareness. It splits on blank
lines first, then builds an indentation tree (`src/tier3.rs`):

```rust
// src/tier3.rs, build_content
let mut p = first;
while p <= last {
    // Paragraph = maximal run of non-blank lines.
    let mut q = p;
    while q <= last && !is_blank(&lines[q]) {
        q += 1;
    }
    sections.extend(build_paragraph(lines, indents, p, q - 1, lang));
    p = q + 1;
    // Skip blank lines between paragraphs.
    while p <= last && is_blank(&lines[p]) {
        p += 1;
    }
}
```

Blank lines inside `param(...)` and inside the giant `switch {...}` shatter
both: the switch node was just L191–198 (the first blank line at L199 ends
the paragraph); each `[Parameter(...)]` attribute group became its own node;
every blank-separated top-level run became its own section. The generic tier
also emits comment-only paragraphs as `comment`/`text` sections. The
441 sections decompose as **351 code + 51 comment + 39 text**; codecore
emits zero comment nodes. Confirming evidence in the 441-line output
(`results/powershell-root-outline/rrg-local-pp.txt`): the header reads
`... pp.ps1  yaml  2566L  tier=generic  @1d8f03`, and the first section is
`[1] text <#  L1-3 (+1)`.

## What was tried on the branch

All measurements are `./target/release/rrg .tmp/fetch/powerpath/pp.ps1`
(depth 1 unless noted), on the repo pp.ps1.

- **Baseline (generic): 442 lines** (441 sections + header), header
  `yaml … tier=generic`. See diagnosis above.
- **Lever 1 — PowerShell TOML profile, draft 1: 10 lines total, but wrong.**
  `profiles/powershell.toml` (id `powershell`, extensions ps1/psm1/psd1,
  line comment `#`, block comments `<#`/`#>`; `block_style = "braces"`;
  strings `"` with backtick escape, `'` with `''` doubling, here-strings
  `@"`/`"@` and `@'`/`'@`; declarations `param`, `switch`, `case`,
  `default`, `fn`, `class`). Drafted in `.tmp/profiles/` via
  `--profile-dir` against the release binary, then copied to `profiles/`.
  The first TOML attempt failed to parse — the `case` pattern contains `'`,
  and TOML single-quoted literal strings cannot contain `'` — so it fell
  back to generic (442 lines); after fixing the pattern to double-quoted
  TOML (`"^\\s*'[^']*'\\s*\\{"`), the profile applied and the output was
  10 lines (9 sections + header), tier=profile — but `param` swallowed
  L21–118.
- **Lever 1, draft 2: 18 lines total (17 sections), param still wrong.**
  Added control-flow declarations (`if`/`elseif`/`else`/`try`/`catch`/
  `finally`/`foreach`/`for`/`while`/`do`; the `} elseif` / `} else` /
  `} catch` forms are their own sibling declarations, matching codecore).
  `param` still ran L21–118, because the assignment-if at L111
  (`$configFilePath = if (Test-Path $scriptConfPath) {`) starts with `$`,
  not `if`, so it is not a declaration, and `brace_end` kept scanning past
  the param's `)` to the first `{` at L111.
- **Lever 2 — `tier2.rs` `brace_end` header-close fix, draft 3: 29 lines
  total (28 sections), param fixed.** `brace_end` now tracks net depth over
  ALL bracket kinds (`all_depth`) and records `header_open` when the decl
  line leaves a group open; for later lines, if `!seen && header_open &&
  all_depth <= 0`, the header's group closed with no block opener, so the
  declaration has no block and ends at its group close. `param` is now
  L21–77, correct.
- **Lever 2b — `brace_end` shared-line fix, draft 4: 28 lines total
  (27 sections).** Closers before the block's first opener are ignored
  (noise from the enclosing construct); when depth hits zero mid-line and an
  opener follows on that line (`} else {`, `} catch {`), the block ends at
  the previous non-blank line (the shared line belongs to the next
  construct, matching codecore); when depth hits zero with no opener after
  it, the block ends on that line; a defensive guard never ends before the
  decl line. After this fix `elseif` is L113–114 and `else` is L115–118
  (previously header-only), plus the gap leaf L119–129 (the `$defaultConfig`
  block). Known edge, recorded: a pathological line like `} {} {` may end
  the block at the previous line instead of on it.
- **Lever 2c — `blockless_end` bound (found while snapshotting the fixture):
  pp.ps1 unchanged at 28 lines; fixture fixed.** A blockless declaration
  now ends where its own bracket group closes, not at `logical_end`
  (which runs to the enclosing block's end, because lines inside any open
  bracket group are not logical starts). Before this fix, the fixture's
  one-line `param([string]$Who)` inside a function body spanned the whole
  function (L18–26); now it is L18. Corner, documented in the code: a
  declaration line ending in a trailing operator after a balanced group
  would lose its continuation lines; no profile declaration has that shape.
- **Lever 3 — detection: header now `powershell … tier=profile`.**
  `src/detect.rs`: `"powershell"` added to `lookup_lang` as `ProfileOnly`
  and `"ps1" | "psm1" | "psd1"` added to `from_extension`. The profile is
  embedded via the `build.rs` glob (any `profiles/*.toml` is embedded), so
  no build-script change was needed. Verified: `rrg --lang powershell`
  gives byte-identical output to the default invocation.
- **Depth 2 verification (draft 4): 40 lines.** The 7 switch cases appear
  as children with exactly the right ranges — add 193–495, list 496–877,
  remove 878–1228, rename 1229–1639, run 1640–2451, set 2452–2561,
  help 2562–2565 — matching the recorded case ranges. Switch shows (+420)
  children at depth 1, (+413) at depth 2.

Final depth-1 section list (27 sections, `results/powershell-root-outline/rrg-repo-pp-final.txt`):

```
[1] comment <#                                L1-3
[2] comment Copyright 2025 Black-Ether (JoJo) L5
[3] comment Licensed under the Apache License, Version 2.0 (the "License"); L7-9
[4] comment http://www.apache.org/licenses/LICENSE-2.0 L11
[5] code Unless required by applicable law or agreed to in writing, software L13-20
[6] param param(                              L21-77
[7] code Write-Debug "DEBUG Post-Param: Set=[$($PSCmdlet.ParameterSetName)]" L79-81
[8] comment #region T1|0.2 Initial Setup      L83
[9] code #1. Import required modules          L85-91
[10] code #2. Initialize global and script variables L93-96
[11] comment #endregion                       L98
[12] comment #region T1|0.3 Configuration     L100
[13] code #0.1| Set Configuration Variables   L102-108
[14] code #0.2 Check for Configuration File |(Validation) L110-112
[15] elseif } elseif (Test-Path $currentDirConfPath) { L113-114
[16] else } else {                            L115-118
[17] code #Prepare Default Configuration Object |(Setup)#Config L119-129
[18] if if ($configFilePath -and (Test-Path $configFilePath)) { L130-150 (+4)
[23] comment #endregion                       L151
[24] if if ($PSCmdlet.ParameterSetName -eq 'HelpSwitch') { L153-162 (+2)
[27] if if ($PSCmdlet.ParameterSetName -eq 'Default' -and -not $PSBoundParameters.ContainsKey('Command')) { L163-166
[28] if if ($PSBoundParameters.ContainsKey('Command') -and $Command -eq 'ls') { L167-169
[29] if if (-not (Test-Path variable:global:PowerPathSizeCache)) { L170-173
[30] if if ($Command -eq 'Add' -and $PSCmdlet.ParameterSetName -eq 'AddCommand') { L174-184 (+3)
[34] if if (($Command -in 'add', 'remove', 'rename') -and (-not ($env:PP_IS_NESTED_RUN -eq 'true'))) { L185-188
[35] comment #endregion                       L189
[36] switch switch ($Command.ToLower()) {     L191-2566 (+420)
```

`rrg get .tmp/fetch/powerpath/pp.ps1 36` returns the switch section
(L191–2566) correctly; IDs and exit codes are unchanged.

## Final counts side by side (depth 1)

| Tool | Lines | Sections/entries | Header/tier |
|------|------|------------------|-------------|
| rrg (this branch) | 28 | 27 | `powershell … tier=profile` |
| rrg (master, before) | 442 | 441 | `yaml … tier=generic` |
| codegos (main) | 16 | 14 | comment tree |
| codecore (default depth) | 32 | 32 | — |

The local pp.ps1 gives the same 28 lines as the repo version. Depth 2: rrg
40 lines, with the 7 cases at exactly the recorded ranges.

## Test-suite results

Full suite on the branch, both profiles, **143 tests, 0 failed**
(100 unit + 38 CLI + 4 property + 1 snapshot). P6 baseline was 140.
New tests: `tier2::tests::paren_group_declaration_ends_at_its_closer`
(param ends at its `)` line; one-line param inside a function body is one
line) and `tier2::tests::else_chain_shared_lines_belong_to_next_node`
(`if`/`elseif`/`else` shared-line ownership). New coverage:
`fixtures/powershell/sample.ps1` (894 bytes; param block, function, switch
with cases, if/elseif/else chain, try/catch, here-string, both comment
forms), a `("powershell", …)` PER_PROFILE entry in `src/tier2.rs`
(expecting kinds `param`, `fn`, `switch`, `case`, `if` and the text
`switch ($Name) {`), and a `("powershell", "fixtures/powershell/sample.ps1")`
case in `tests/snapshots.rs` with a committed
`fixtures/powershell/expected.txt` (reviewed by hand). The snapshot test
compares all 19 languages; no other language's snapshot changed, and the
per-profile fixture test passes for all 19 profiles, so the `brace_end`
changes did not regress another language's outline. E1 was NOT re-run (its
numbers describe the pre-fix binary and are a frozen P6 record).

## What is still different from codecore's 32 lines, and why

- **Comment nodes (9 sections).** rrg has 4 header-comment lines ([1]–[4])
  plus 5 `#region`/`#endregion` marker lines ([8], [11], [12], [23],
  [35]) where codecore has 0: codecore drops comments entirely, while rrg
  deliberately keeps comment sections. The license-header block (L1–20) is
  5 rrg nodes ([1]–[5], the last a `code` leaf) vs 0 in codecore.
- **Gap leaves vs per-statement lines.** rrg groups consecutive top-level
  statements into one gap leaf (e.g. L79–81 is one leaf vs codecore's 3
  lines; L85–91 one leaf vs 6 lines) — same content, fewer lines, arguably
  better for tokens. The `[CmdletBinding]` block (L18–20) merges into the
  license-tail gap leaf; codecore shows it as its own line.
- **The assignment-if at L111 stays a gap leaf.** `$configFilePath = if
  (Test-Path $scriptConfPath) {` starts with `$`, so it is not a
  declaration; rrg folds it into leaf [14] (L110–112) while codecore shows
  it as its own line with "(1 more)". The `elseif`/`else` at L113/L115 do
  match codecore's lines.
- **Child counts differ in kind.** rrg's switch shows (+420) children;
  codecore's shows "(1381 more)" hidden lines — children vs hidden lines,
  not the same unit. rrg's switch section starts at L191 because the
  `#T1|2 Main Command Processing` comment line immediately above it is
  attached to the section; codecore's switch line is L192.
- **The target itself is open** (ASSUMPTIONS.md #77): Jo has not said
  whether rrg should aim for codecore's 32 or codegos's 14. The branch
  lands at 27 sections — between the two, and structurally the codecore
  shape (the switch cases and the top-level statements are all there at
  depth 2), with the author's comment markers visible at depth 1.

## Files changed on this branch

- `profiles/powershell.toml` (new, 19th profile)
- `src/detect.rs` (powershell in `lookup_lang` + `from_extension`)
- `src/tier2.rs` (`brace_end` header-close + shared-line fixes,
  `blockless_end`; profile count test renamed to
  `embedded_profiles_load_all_nineteen`; powershell PER_PROFILE entry;
  two new regression tests)
- `fixtures/powershell/sample.ps1` + `fixtures/powershell/expected.txt` (new)
- `tests/snapshots.rs` (powershell case added)
- `README.md` (profile counts 18 → 19 in 7 spots)
- `ASSUMPTIONS.md` (entry #77, open ambiguities)
- `results/powershell-root-outline-experiment.md` (this file)
- `results/powershell-root-outline/` (raw reproduction + final outputs)

DECISION.md / REPORT.md / bench/ were left untouched as frozen P6 records.
The uncommitted E6 files (`eval/e6_llm.py`, `results/e6-llm-C-dev.json`,
plus 5 untracked E6 result files) were carried over from master untouched
and are NOT part of this branch's commit.

## Tree output mode (follow-up, 2026-11-30)

Jo asked for a second rendering of the same outline: a tree view with no
`[N]` IDs (the `get` read feature is not implemented on Jo's side, so IDs
are dead weight in that view). Jo's hand-drawn example is a **reference,
not an exact spec** (confirmed 2026-11-30 22:13 CST): reproduce its shape
and structure by rule; where the reference is loose or approximate, the
rule's honest output wins and the difference is listed below. The default
numbered format, IDs, and `rrg get` are untouched — tree mode is the
ID-free reading view, the default mode is the one `get` addresses.

### Derivation rules (written before coding)

The tree renderer (`src/tree.rs`, `--tree`) renders from the existing
outline model (nodes with ranges and children) plus the file's source
lines. Nothing pp.ps1-specific is hardcoded: every rule below is
mechanical and applies to any file rrg can outline.

**R1. File title line.** `<basename>: <description>` where the description
is the `Purpose:` line of the leading comment block, verbatim, with one
trailing `.` stripped. (pp.ps1 L3: "A script for managing command and
path bookmarks with conditional execution in PowerShell.") Fallback: the
first content line of the leading comment block; else the basename alone.
Jo's wording ("command & path bookmarks with conditional execution") is
an edit of the Purpose text — the rule keeps the Purpose text verbatim.

**R2. Header child.** If the file starts with a comment block, it becomes
one child line `L<first>-<last>  Header: <summary>`, rendered with a `│`
prefix directly under the title, followed by a `│` blank line. Range =
block start to the closing-delimiter line (`#>`). Summary = `© <rest>` from
a `Copyright <rest>` line, plus `, <name> <version>` from a `Licensed
under the <name>, Version <version>` line; if neither is found, the first
content line. (pp.ps1: "© 2025 Black-Ether (JoJo), Apache License 2.0".)

**R3. Groups from author markers.** Source lines are scanned for group
markers: `#region <tag>|<title>` opens a region group; `#<tag>|<title>`
with tag `T<digits>` opens a plain group; `#endregion` closes the
innermost region group. Groups tile the file: the first group starts at
line 1, each later group starts at its marker line, each group ends at
the line before the next group's marker (last group: end of file).
Group title = marker text with the `T<digits>|` tag dropped and, for
other `word|` prefixes, the `|` replaced by a space; region groups get
` (region)` appended. Groups show no child-count suffix. (pp.ps1:
0.1 L1-82, 0.2 L83-99, 0.3 L100-152, 1 L153-190, 2 L191-2566 — the
partition rule reproduces every range in the reference exactly.)
A section whose attached comment matches a group-marker pattern is a
group title, not a node title; other attached comments are node titles.

**R4. Members.** Within a group, the outline's top-level sections
become member nodes in order. `#region`/`#endregion` marker sections
are consumed by the group. A comment-headed gap leaf immediately
followed by an if/elseif/else chain merges with the chain into one
conditional node titled by the comment (pp.ps1 L110-118: the `#0.2`
comment leaf + the assignment-if's elseif/else siblings); its children
are one line per branch, labelled by the branch's header line.
Sections are labelled by their **declaration line** (first non-comment,
non-blank line at or after the section start), not by the
comment-attached start line: the switch is L192, the 0.3 if is L131.
Member ranges extend through a trailing blank line to the line before
the next member (pp.ps1: L85-92, L93-97, L102-109).

**R5. Node titles.** A node's title is its attached comment when present
(cleaned per R3), else its section description (first declaration line,
whitespace-normalized). `if`/`elseif`/`else` nodes show the condition
paraphrase (R8) instead of the raw `if (...) {` text; `if` drops the
keyword, `elseif` keeps it, `else` is bare. Collapsed declaration nodes
fold at the last `{` (else last `(`) on the declaration line and show
` … ` + the closer: `param( … )`, `switch ($Command.ToLower()) { … }`.

**R6. Collapsed suffixes.** A collapsed node with children shows
` (N children)` (N = direct children in the outline tree); a collapsed
leaf shows ` (N lines)`. No other suffixes.

**R7. Statement expansion.** A leaf of kind `code` (gap leaf) with at
most 20 lines expands into one detail line per statement (R8); larger
leaves collapse per R6. Declaration-kind leaves (`if`, `param`,
`switch`, `fn`, …) never expand — they render as one line. Statements
are split from the leaf's lines by bracket balance (strings, line/block
comments, and here-strings skipped); consecutive assignments to the same
`$var` merge when the later RHS mentions the variable, substituting the
earlier summary (pp.ps1 L104-105, L106-107, L86-87, L88-89). Detail
lines are `L<range>  <summary>` with the range in a fixed-width field.

**R8. Statement summaries (generic, PowerShell-flavored).**
- Assignment `$x = <rhs>` → `$x → <rhs>`. `Join-Path -Path <A>
  -ChildPath <B>` → `<A>\<B>` where `$PSScriptRoot` renders as
  `<script dir>`, `$PWD` as `<$PWD>`, other `$var` as the variable name.
  A bare `$x` statement → `$x`. A `[PSCustomObject]@{…}` RHS → the type
  + `@{ … }`.
- Command `Verb-Noun <args>` → command + first non-flag argument +
  `(<flags>)`, where `-Name <v>`-style parameter pairs contribute only
  their value and bare `-Flag` / `-Flag <v>` pairs are listed. Dot-source
  `. <expr>` → `dot-source <last quoted string>`.
- Condition paraphrase: strip `$` (last dotted segment kept:
  `$PSCmdlet.ParameterSetName` → `ParameterSetName`, `$env:X` → `X`),
  `Test-Path <x>` → `<x> exists` (dropping a `variable:global:` prefix),
  `.ContainsKey('X')` → `X bound`, `-eq` → `=`, `-ne` → `≠`,
  `-not (A -eq B)` → `A ≠ B`, `-and`/`-or`/`-not` → `and`/`or`/`not`,
  `-in` stays `in`, outer parens stripped.
- Comment line → cleaned comment text (R3). Anything else → the line
  itself, whitespace-normalized and truncated.

**R9. Layout.** Section/group lines: `<tree prefix><title>` padded to a
common column, then the range (`Lx` / `Lx-y`). Detail lines:
`<tree prefix><range>` in a fixed-width field, then the summary. Blank
lines separate top-level groups. Tree prefixes use `├──`, `└──`, `│`.

### Amendments (as built — where the implementation differs from the pre-coding draft)

- **R3, `#endregion`.** The draft said `#endregion` closes a region
  group. As built, groups tile purely by openers (first group starts at
  line 1, each later group at its marker, each ends the line before the
  next marker); `#endregion` is only consumed as a marker section and
  never moves a boundary.
- **R3, column-0 markers.** Only **unindented** (column-0) markers
  create groups. The switch body contains indented `#region [T2|…]`
  lines (e.g. L198 `#region [T2|A. ADD COMMAND]`); without this rule
  group 2 ended at L197 instead of L2566.
- **R3, header vs marker.** The leading comment block stops at a group
  marker line: L19 (`#T1|0.1 Parameter Definition`) is the first group's
  title, not header text, so the header is L1-18, not L1-19.
- **R4/R7, gap detection.** The draft gated comment-headed leaves on
  the model's `gap` flag. Profile sections are not gap leaves (their
  heading comment is their description), so the renderer detects
  comment-headed sections directly from the source lines: a childless
  section with no attached comment whose first non-blank line is a
  non-marker comment line. Same rule gates the if-chain merge.
- **R6, where the count sits.** A member-title container carries the
  ` (N children)` suffix; its self-leaf line carries none (otherwise
  the count would appear twice). Ordinary containers get the suffix
  only when their children are hidden by depth.
- **R7, bare leaves.** A childless `code` **or `imports`** section with
  no heading comment renders as one bare leaf: first-statement summary
  over the full span, with ` (+N)` for the remaining statements.
  (pp.ps1 L79-81; Python `import os` L8-10 ` (+2)`.)
- **R7, blank separators.** Blank lines separate top-level **groups**
  only. In the ungrouped case the top-level sections are siblings and
  render as a compact tree with no blank separators.
- **R8, Join-Path resolution.** Other `$var` resolve through the
  per-leaf var map when the variable was assigned earlier in the same
  leaf (this is what makes L104-105/L106-107 chain); otherwise the
  variable name is kept.
- **R8, `-in` lists.** `$X in 'a', 'b', 'c'` renders as
  `X in a / b / c` (two or more quoted literals, quotes dropped).
- **R8, bare identifiers.** Assignments are not PowerShell-only:
  `VERSION = "1.0.0"` → `VERSION → 1.0.0`; a leading `let`/`const`/
  `var`/`final`/`mut` is skipped (`let mut x = 5` → `x → 5`).
  Same-variable merging and the var map use word boundaries on both
  sides for bare names (so `x` does not match inside `max`).
- **R8, control headers.** A statement starting with a control keyword
  (`if`, `while`, `for`, `switch`, `try`, `catch`, …) renders as the
  header with its trailing `:`/`{` stripped
  (`if __name__ == "__main__"`), not as a command summary.
- **R8, here-strings.** A here-string opener (`@"`/`@'`) anywhere on a
  line starts a here-string; the statement runs to the closer line, and
  an RHS that is a here-string renders as just the opener (`$text → @"`).
- **R8, fold details.** The fold ignores openers inside strings
  (`"…[$($x)]"` does not fold the line) and strips a leading `}`
  (`} catch {` → `catch { … }`). Command operands lose their quotes
  for display.

### Diff vs the reference (filled in after implementation)

The rule output and Jo's reference have the **same 44 lines, same
groups, same members in the same order**. All five group ranges match
exactly (0.1 L1-82, 0.2 L83-99, 0.3 L100-152, 1 L153-190,
2 L191-2566). All member ranges match except L120 (below), and all
detail ranges match. The header summary text matches exactly
("© 2025 Black-Ether (JoJo), Apache License 2.0"); only its range
differs. Line-by-line differences, rule output first:

- **Title line.** Reference: `PowerPath.ps1: command & path bookmarks
  with conditional execution`. Rule: `pp.ps1: A script for managing
  command and path bookmarks with conditional execution in PowerShell`
  — the actual basename plus the Purpose text verbatim (R1).
- **Header range.** Reference L1-19, rule L1-18. L19 is the first
  group's marker line, not header text; the header block closes at
  L18 (`#>`).
- **`L21 param( … )`.** Reference `(6 children)`, rule `(57 lines)`.
  The param block is a tree leaf; "6" counts parameters, which the
  outline model does not represent.
- **`L79-81 Write-Debug`.** Reference merges all three statements into
  a topic list ("ParameterSetName, Name bound?, CommandScript
  bound?"). Rule shows the first statement plus ` (+2)`.
- **L86-89 Join-Path lines.** Reference drops the `<script dir>`
  prefix (`$helpModulePath → Lib\help\PP.Help.psm1`); rule keeps the
  full resolved path (`→ <script dir>\Lib\help\PP.Help.psm1`). The
  reference keeps `<script dir>` for the config paths (L104-107) but
  drops it here — no consistent rule.
- **L90-91 Import-Module.** Reference: `Import help module (-Force,
  -ErrorAction Continue)` — a semantic shortening. Rule:
  `Import-Module <script dir>\Lib\help\PP.Help.psm1 (-Force,
  -ErrorAction Continue)` — the command name plus the resolved path.
- **Assignments generally.** Reference mixes `=` and `→` with no
  consistent distinction (`$configFileName = …` but
  `$helpModulePath → …`); rule uses `→` for every assignment.
- **Titles generally.** Reference lowercases them ("Set configuration
  variables", "Check for configuration file", "Prepare default
  configuration object"); rule keeps source case.
- **L94.** Exact match: `dot-source pp_globals.ps1`.
- **L103.** Reference keeps the quotes (`$configFileName =
  "pp_settings.json"`); rule strips them (`→ pp_settings.json`).
- **L111/L113 branches.** Reference: `script-dir config exists → use
  it`, `elseif current-dir config exists → use it`. Rule:
  `scriptConfPath exists → $scriptConfPath`,
  `elseif currentDirConfPath exists → $currentDirConfPath` — the
  condition paraphrase plus the branch body's first statement, not a
  semantic paraphrase.
- **L115 else branch.** Reference: `else (fallback)`. Rule:
  `else → Write-Warning Configuration file '$configFileName' not
  found in script dir…` — the body's first statement, truncated.
- **L120.** Reference shows L120 only; rule shows the full statement
  span L120-129 (the 10-line `[PSCustomObject]@{…}` hashtable).
  The reference itself uses full spans for the other multi-line
  statements (L86-87, L104-105), so L120 reads as shorthand.
- **0.3 Set Configuration.** Reference `(3 children)`, rule
  `(2 children)`. The outline tree has 2 direct children (`try`,
  `catch`).
- **L131.** Reference: `if config file found → load it`. Rule:
  `configFilePath and (configFilePath exists)` — the condition
  paraphrase; the rule adds no body hint.
- **Group 1 if-leaves (L154/163/167/170/174/185).** Reference
  paraphrases condition + body purpose ("HelpSwitch parameter set →
  show help", "Default set with no -Command → (handled)",
  "Create global PowerPathSizeCache if missing"). Rule gives the
  condition paraphrase only, and adds ` (2 children)` / ` (1 child)`
  suffixes on L154/L174 where the reference shows none. L185:
  reference `add / remove / rename, when not a nested run
  (PP_IS_NESTED_RUN ≠ 'true')`; rule `(Command in add / remove /
  rename) and (PP_IS_NESTED_RUN ≠ 'true')` — the variable name and
  the parens are kept, "when not a nested run" is semantic.
- **2 Main Command Processing.** Reference `(6 children)`, rule
  `(7 children)`. The file has 7 switch cases (add, list, remove,
  rename, run, set, help). Switch leaf: reference `~1,380 lines,
  folded`, rule `(7 children)` — the true span is 2,376 lines
  (L191-2566), so "~1,380" is not derivable either.
- **Alignment.** Reference spacing is hand-drawn (variable gaps,
  5-space detail indents). Rule uses uniform 4-char tree segments, a
  per-sibling-group detail range field, and a label-first range column
  capped at 64.

### Genericity evidence (filled in after implementation)

`--tree` was run on three fixtures plus the pp.ps1 reference file.
No pp.ps1-specific text appears in any of them (the renderer has no
pp.ps1 literals outside comments and test expectations; verified by
grep over `src/tree.rs`). Outputs:

- **PowerShell fixture** (`fixtures/powershell/sample.ps1`, 10 lines):
  title + header from the leading comment, `[CmdletBinding()]` and
  `param( … )` as top-level leaves, `function Get-Greeting { … }
  (4 children)`, `$text → @"` L28-30 (here-string as one statement),
  `switch ($Name) { … } (3 children)`, `try { … }` /
  `catch { … }` (leading `}` stripped). No groups (no author markers),
  so no blank separators — a compact tree.
- **Python fixture** (`fixtures/python/sample.py`, 11 lines): title and
  header from the docstring (shebang skipped),
  `import os L8-10 (+2)`, `VERSION → 1.0.0 L12-13 (+1)` (bare-identifier
  assignment), `class Parser: (2 children)`, `def main( … )`,
  `if __name__ == "__main__" L43-44 (+1)` (control header),
  `def logged( … )`, `def greet( … )`, `class Greeter: (1 child)`.
- **Rust fixture** (`fixtures/rust/sample.rs`, 10 lines):
  `use std::collections::HashMap;`, `pub struct Parser { … }`,
  `impl Parser { … } (2 children)`, `fn main() { … }`,
  `pub trait Parsable { … }`, `impl Parsable for Parser { … }
  (1 child)`, `mod helpers { … } (1 child)`.
- **pp.ps1** itself: output byte-identical before and after the
  genericity fixes (verified by diff).

Golden snapshots: `fixtures/{powershell,python,rust}/expected-tree.txt`,
covered by the new `golden_tree_snapshots` test (default depth 1).
CLI tests cover: no `[N]` ids in tree mode, branches drawn,
`--tree --json` yields JSON (JSON wins), and `rrg get` still addresses
sections by id. Full suite green in release and debug (157 tests:
110 lib + 41 CLI + 4 property + 2 snapshot); no other language's
numbered snapshot changed.

### Underivable items in the reference (filled in after implementation)

Things in Jo's example that no rule on the outline model + source
lines can produce (the rule's honest output is listed in the Diff
above for each):

1. The title wording ("command & path bookmarks with conditional
   execution") and the basename "PowerPath.ps1" — the file is pp.ps1
   and its Purpose text is longer; the reference is Jo's shorthand.
2. Header range L1-19 (the marker line belongs to group 0.1).
3. Param "(6 children)" — counts parameters, not outline children.
4. The Write-Debug topic merge across three statements.
5. "Import help module" / "Import execution module" — semantic
   shortenings that drop the module path.
6. The `=` vs `→` split across assignments (no consistent rule).
7. Lowercased member titles (rule keeps source case).
8. Branch body paraphrases: "script-dir config exists → use it",
   "else (fallback)", "if config file found → load it", "HelpSwitch
   parameter set → show help", "→ (handled)", "Create global
   PowerPathSizeCache if missing", "when not a nested run".
9. "(3 children)" on 0.3 Set Configuration (tree: 2).
10. "(6 children)" on Main Command Processing (tree: 7 cases).
11. "~1,380 lines, folded" on the switch leaf (true span: 2,376 lines).
12. L120 only for the 10-line hashtable (rule: full span L120-129).
13. The selective placement of "(N children)" — the reference puts it
    on param, 0.3 Set Configuration, and Main Command Processing, but
    not on L131/L154/L174 or on groups 0.1/0.2/0.3/1. The rule
    annotates consistently: every collapsed node whose children are
    hidden by depth.

