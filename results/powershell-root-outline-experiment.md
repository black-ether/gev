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
