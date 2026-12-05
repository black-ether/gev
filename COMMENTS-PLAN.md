# Plan: comment outline for the rrg CLI

Status: IMPLEMENTED 2026-12-05 — see "Jo's decisions" below and
ASSUMPTIONS.md item 126.
Branch: `feature/comments-outline` (from `feature/tui-viewer` @ a156efa),
worktree `~/workspace/rrg-tui-viewer`. Do not push.

Jo: "the current rrg lacks the comment outline, i want to add that first.
the tui version already does that with a little tweak so you can reference
that if relevant." Once this lands, compare it to codecore and codegos
(that comparison is a separate step, outlined in §5, not run here).

## 0. Baseline verified 2026-12-05 (this branch, before any change)

- `cargo test --all` (rrg): lib 195 + CLI 46 + extraction_comments 9 +
  extraction_stats 3 + property 4 + snapshots 2 = **259, all pass**.
- `cargo test` (tui/): lib 313 + main 7 pass; golden 1 pass, **1 fail:
  `golden_dump_outputs`** — the known pre-existing stale pp.ps1 golden
  (local pp.ps1 differs from the one the golden was generated from), NOT
  a code bug. Do not regenerate goldens; the implementation must leave
  exactly this one failure and nothing new.
- Working tree clean. No implementation code written for this plan.

## 1. What exists already (read, not guessed)

### 1.1 Module B — `src/extract/comments.rs` (~1900 lines)

`extract_comments(SourceInput) -> CommentExtraction`. A small
language-profile state-machine lexer: comment markers inside strings,
template literals, raw strings and common heredoc forms are NOT treated
as comments (per-profile string handling: Python triple-quoted/raw,
Rust `r#"..."#`, Go backticks, JS template `${}` expressions, Lua long
brackets, PowerShell here-strings, shell/Ruby/PHP heredocs, MATLAB
transpose-`'` guard). Shebang is code, never a comment. `#endregion`
is a directive line, not a comment.

Public model:

- `CommentFragment` — one line comment or one block comment: `range`
  (1-based inclusive), `marker`, `block_comment`, `placement`
  (`Standalone` / `Leading` / `Trailing` / `Embedded`), `raw_text`,
  `text_lines` (delimiters + decoration removed), `roles`.
- `CommentBlock` — a run of consecutive standalone line comments, or
  one self-contained block comment: `range`, `fragments`, `title`
  (`Option<String>` — first sentence, decoration stripped, capped at
  80 chars; `None` when the block carries no letter-bearing title,
  e.g. separator-only or bare-number), `indent`, `roles`.
- `SectionCandidate` — "a titled standalone block plus the following
  code it plausibly introduces": `title`, `title_block`,
  `header_blocks` (consecutive titled blocks with no code between them
  group together, unless either is a block comment), `header_range`,
  `range` (first header block through associated following code),
  `following_code_range` (`Option`), `indent`, `structured` (explicit
  structured marker: `#region`, numbered label, framed title,
  MATLAB `%%`).
- `CommentExtraction` — `language`, `supported`, `total_lines`,
  per-line `lines: Vec<LineClassification>` (Blank/Code/Comment/Mixed),
  `fragments`, `blocks`, `section_candidates`, plus
  `leading_code_range: Option<LineRange>` and
  `unassociated_code_ranges: Vec<LineRange>`.
- Roles: `LicenseHeader`, `FileHeader` (block starts ≤ line 3),
  `DeclarationDocumentation` (doc-comment syntax or directly against a
  declaration line), `LogicalSectionMarker`, `InlineExplanatory`,
  `CommentedOutCode` (heuristic), `Ordinary`.

Two deliberate divergences from the Python prototype
(`comment_scan.py`), documented at the top of the module:

1. The prototype starts the first section at line 1, assigning all
   leading code to the first comment — even when that comment is
   indented inside a function. Module B: a candidate starts at its
   own comment; leading code is reported separately as unassociated
   (`leading_code_range`, included in `unassociated_code_ranges`).
2. The prototype associates following code until the next marker or
   EOF regardless of scope. Module B: association also stops at a
   clear dedent to a non-closing code line after code has been
   associated; the excluded code is reported as unassociated.

Other assembly rules that matter for the CLI: title-less blocks
(separator-only, bare number) are ignorable lines, never section
markers; a title block's roles gain `LogicalSectionMarker`; candidate
association runs to the line before the next candidate's header
(then trailing ignorable lines are trimmed back).

### 1.2 Module C — `src/extract/stats.rs`

`comment_statistics(&CommentExtraction) -> CommentStatistics` reuses
Module B's per-line classifications — the file is lexed once, never
re-scanned. `extract_comment_statistics` is the convenience entry
point (lex + count). Counting conventions: every line is exactly one
of blank/code/comment/mixed, so the four counts sum to `total_lines`;
a mixed line counts as code for `comment_percentage` (tokei
convention; `mixed_lines` is reported separately). Also reports
`standalone_block_count`, `comment_fragment_count`,
`section_candidate_count`, `structured_section_marker_count`, and a
`CommentDistribution` (comment lines by quarter + fragments by
placement). Deliberately no threshold: "choosing between code,
comment, and hybrid outlines from these numbers is a rendering
decision that has deliberately not been made yet." tokei is ruled out
as a dependency (aggregate counts only, no line ranges; large
dependency tree) — it remains an external cross-check oracle.

### 1.3 `src/extract/common.rs`

`SourceInput { content, language, path }` — extractors never load
files themselves; file loading stays with the caller. `LineRange` is
1-based, inclusive at both ends; text is normalized with
`rules::normalize_lines` (BOM stripped, CRLF/lone-CR → LF). Byte
offsets are deliberately NOT part of the public coordinate system
(normalization can move bytes; line coordinates are stable and are
what the existing `Section` model uses).

### 1.4 Language-id adapter (commit 42181e6)

"lib: port extraction Modules B (comments) + C (statistics) from
feature/extraction-modules". Verbatim port of
`src/extract/{comments,stats,common}.rs` plus integration tests;
`mod.rs` exposes only B, C and the shared common types (Modules A
Markdown and D CLI deliberately not ported). The adapter, at the
profile lookup in `comments.rs`:

- `tsx` canonicalizes to `typescript` (main line detects `.tsx` as
  its own id; TSX comment syntax is TypeScript's `//` + `/* */`).
- `scss` / `less` resolve to the C marker set (`//`, `/* */`) lexed
  with the JavaScript string profile (closest fit; both were split
  out of `css` when the tree-sitter CSS grammar landed). Plain `css`
  keeps its block-only profile — CSS has no `//` comments.
- `css` / `html` already had profiles.

Three adapter tests pin the resolutions (`tsx_resolves_to_the_
typescript_comment_syntax`, `scss_and_less_resolve_to_c_style_
comments`, `html_resolves_to_the_html_comment_syntax`). Parity
spot-check in the commit message: the ported extractor still yields
**421 section candidates on the live pp.ps1**, matching the
extraction branch's verified count. No new dependencies; Cargo
manifests untouched. Root suite went 237 → 259 at that commit.

### 1.5 gev's comments view — `tui/src/comments.rs` (614 lines)

`build(extraction, physical) -> CommentsData { stats, sections, nodes }`,
computed once per file load, cached on the model, invalidated on
reload. Each candidate becomes one synthetic `Section` (kind
`comment`, description = candidate title), nested by the *combined
rule* — a display decision made in the viewer, never in Module B,
whose candidates stay a faithful flat record:

- **Physical depth dominates.** A candidate's container path is the
  chain of code sections in the physical outline containing its
  header line (index path). Physical `comment` sections and gap
  leaves are transparent (neither is code structure). A section
  starting *at* the header line is the candidate's subject, not its
  container (tiers fold leading comments into the following
  declaration's range).
- **Indent breaks ties within one container.** Frames in the same
  container pop unless the frame is at least 2 visual columns
  shallower (a 1-column difference is alignment noise — PowerShell
  aligns comments to code, producing indents like 5/13/17). A frame
  whose container path is a strict prefix of the candidate's never
  closes on indent.
- **Numbered labels override indent.** A title beginning with a
  dotted-number label (`1.`, `1.2`, …) maps level → effective indent
  `(level − 1) × 2`, so `1.1` nests under `1.`, sits as sibling to
  `1.2`, and `2.` closes both, regardless of raw indents.

`#region` pairing is deliberately NOT attempted: region starts are
identifiable, but Module B's lexer classifies `#endregion` lines as
directives and their positions are not exported in
`CommentExtraction`, so a region frame would have no principled
closing point without re-lexing or changing Module B.

Display spans follow indent-outline discipline: a comment section's
range runs from its header to just before the next candidate that is
not its descendant, so folding a parent hides its whole subtree
through the ordinary row machinery. Uncovered lines render as gap
lines exactly as in the structure view.

The `m`-key gate (`tui/src/app.rs`, `toggle_comments` + state
restore): the comments view applies only when the extraction is
`supported` AND `section_candidate_count >= 3`. Fewer than 3 (and not
forced by a second `m` press) shows the refusal
"comments: only N section(s) (P% of lines) — not much to show ·
press m again to show anyway"; unsupported shows "comments: no
comment profile for {lang}". The stored comments-view preference
revives only on files where it applies. Each view keeps its own fold
state; the header shows a `[comments]` badge.

### 1.6 What codegos already does

Binary `~/go/bin/codegos` (repo copy not present in this workspace;
DESIGN.md copies at
`~/workspace/hermes-experiment/phase4a/engines/codegos/DESIGN.md` and
`~/workspace/rrg/.tmp/fetch/codegos-experimental/DESIGN.md`). Three
modes: `codegos <file> [--plain | --json]`,
`codegos <file> go <line> [--full]`,
`codegos <file> show <start>-<end>`. **Go / Python / PowerShell only**
(`.go`, `.py`, `.ps1` / `.psm1` / `.psd1`). Core idea (DESIGN.md):
"the semantics come from the AUTHOR'S COMMENTS, not machine
inference. Numbered/structured comments are the program's plan,
already written." Output is a flat list
`start-end | Title (N children) [block a-b]` plus a tree mode.
Observed on the live pp.ps1 (2,570 lines): the 1–19 file-header block
becomes one entry whose title is the entire license text
untruncated, then `region T1|0.2 Initial Setup`, `1. Import required
modules`, etc. — i.e. codegos titles are raw first-block text, not
first-sentence/80-char titles, and it has no dedent-stop rule and no
leading-code separation.

### 1.7 What the Python prototype `comment_scan.py` already does

`~/workspace/flag-prototype/comment_scan.py` (717 lines, stdlib only).
Per-extension comment table (line markers + block pairs; kept in step
with codecore's table where forms overlap). Rule (Jo, 2026-12-01): a
section is a standalone comment line plus the code up to the next
standalone comment; blocks with no code between them are one section;
a block comment is always its own section and never merges. Titles:
first sentence, 80-char cap, numeric-label exception (`1.`, `1.1`,
`0.2`, `T1|0.2` are labels, not sentence ends), separator-only lines
ignored, `#region NAME` titles a section / `#endregion` is a closer.
`--tree` nests by indentation; `--depth N` folds the tree. **Code
before the first comment and after the last comment is NOT shown** —
explicitly deferred ("folding those spans structurally, like
codecore does, is the end-stage step"). Headers inside multi-line
strings can be misread (no string tracking); nested block comments
end at the first closer. Docstrings do not count (they are string
literals, not comments). Its docstring claims 391 sections on pp.ps1
("a pure indent scope matches the comment sections in only 2/391").

### 1.8 What codecore does (for the later comparison, not this step)

Structural outline only (functions/classes/etc.); comments attach to
declarations, they are never sections themselves. Go stdlib only,
`--depth` folding, `--ask` BM25 retrieval. It has no comment-outline
mode at all — that is the gap on the codecore side.

### 1.9 What rrg would be adding that none of the above has

- A **comment outline inside the rrg binary**, over Module B's
  lexer (string/heredoc-aware, unlike `comment_scan.py` and
  codegos' regex scan) and **~40 language ids** (vs codegos' 3
  languages and the prototype's extension table) — see §3.
- **Unassociated code reported, not dropped**: Module B exposes
  `leading_code_range` / `unassociated_code_ranges`; the prototype
  drops leading/trailing code entirely and codegos folds everything
  into the nearest comment block.
- **Dedent-aware association**: a candidate's code stops at a clear
  dedent, where the prototype runs to the next marker or EOF.
- **First-sentence, 80-char titles** with roles (license/file-header/
  doc/structured) carried through, where codegos prints raw block
  text (the pp.ps1 license paragraph as one title).
- **JSON output** carrying ranges + titles + stats, in rrg's idioms.

## 2. CLI interface decision

### 2.1 What the CLI looks like today (`src/cli.rs`, 1222 lines)

- Default outline: `rrg [OPTIONS] <PATH>... [DEPTH]` (multiple
  paths; directories walked recursively, gitignore-respecting).
- Subcommands in the `Command` enum — only two exist: `Line { spec,
  path }` (`rrg line <SPEC> <PATH>`, lines inlined under their
  section, `>`-marked) and `Find { fixed_strings, context, pattern,
  path }` (`rrg find <PATTERN> <PATH>`, matches inlined the same
  way). **Correction to earlier notes: there is NO `get` or `ids`
  subcommand in this tree** — the doc comment at the top of cli.rs
  and the usage string (`rrg get [OPTIONS] <PATH> <ID>...`) mention
  `get`, but the enum has no such variant; `get`/`ids` do not exist
  here. (The stale usage string is worth fixing in passing.)
- Global flags (work after subcommands too): `-d/--depth`,
  `--tree`, `--show-comments`, `--standalone-comments`, `--tier`,
  `--profile-dir`, `--lang`, `--max-file-bytes` (default 2 MB),
  `--max-section-lines`, `--merge-min`, `--sig-len` (100),
  `--comment-len` (80). Top-level-only: `--json`, `--stats`,
  `--max-tokens`. Exit codes 0 success / 1 partial / 2 usage;
  diagnostics and notices go to stderr, outline to stdout.
- Published library entry points (`outline_text` / `outline_file`,
  `OutlineOutcome::{Outlined, Skipped, Failed}`) are what gev
  consumes (B1); the CLI is a caller of them. `load_text_file`
  (memory-mapped above 64 KiB, size limit, NUL/binary check, lossy
  UTF-8) is the shared file loader.
- Renderers (`src/output.rs`): text is a header line (just the file
  path, `render_header`) then `{range} | {indent}{description}` rows
  with the range column padded to the widest range
  (`range_str`/`max_range_width`, `L563-577` / `L120` forms);
  `render_outline_json` emits one JSON object per file with
  `path/lang/tier/hash/total_lines/depth_requested/depth_used/
  sections[]/stats` plus optional `fallback_reason`/`lang_unknown`/
  `degraded`; section objects carry `kind/description/start_line/
  end_line/comment/synthetic/hidden_descendants/children` plus
  optional `start_byte/end_byte/members`. `--max-tokens` depth
  reduction and `--tree` (ID-free tree view) are structural-outline
  machinery.

### 2.2 Recommendation: a new subcommand `rrg comments <PATH>`

```
rrg comments [--json] [--tree] [-d N] [--lang NAME] <PATH>
```

Why a subcommand, not a flag:

- It parallels `line` and `find`: one view over one file, its own
  help text, its own exit codes — the CLI's established shape for
  "a different thing to do with a file".
- A flag (e.g. `--comments`) on the outline command would collide
  with the existing `--show-comments` / `--standalone-comments`
  semantics (those attach comments to the *structural* outline) and
  would drag in outline-only machinery (`--depth` as structural
  depth, `--max-tokens` depth reduction, `--tree` as the structural
  tree view) whose meanings do not transfer to candidate lists.
- A subcommand keeps the structural outline byte-identical: no
  change to `run_outline`, `OutlineOpts`, the `Section` model, or
  gev. The comment outline is a **separate mode, not merged** into
  the structural outline (the hybrid/code+comment hierarchy is a
  different, undecided step — see §6).

### 2.3 What the command prints

**Text (default).** Header line = file path (same `render_header`
idiom). Then one row per section candidate, in source order:

```
L2-84   | param(
L103-110 | 0.1| Set Configuration Variables
```

i.e. the existing numbered-text idiom: range column padded to the
widest range, `|` separator, title. Row range = the candidate's
`range` (header block through associated code); title = the
candidate's `title` (first sentence, ≤ 80 chars). With `--tree`,
rows nest by the nesting rule (§2.4) with rrg's existing tree
indent, and `-d N` caps the displayed depth (0 = roots only,
mirroring `comment_scan.py --depth`).

**Unassociated code** is shown, not silently dropped — this is the
point of §1.1's divergence 1. Recommended form (needs Jo's sign-off,
§6): after the candidate rows, a footer block listing each
unassociated span, e.g.

```
unassociated code: L1-1, L...-...
```

(`leading_code_range` is already the first entry of
`unassociated_code_ranges` when candidates exist — print the list
once, do not double-print the leading span.) Alternative considered
and NOT recommended as default: rendering unassociated spans as
`code`-kind rows interleaved in source order — it would look like
sections and confuse the "comment outline" reading; keep them in a
clearly-marked footer.

**JSON (`--json`).** One JSON object per file, mirroring
`render_outline_json`'s top-level shape but with a comment schema:

```json
{
  "path": "...", "lang": "powershell", "total_lines": 2570,
  "supported": true,
  "sections": [
    {"kind": "comment", "title": "param(", "header_start": 2,
     "header_end": 84, "start_line": 2, "end_line": 84,
     "following_code_start": 85, "following_code_end": 84,
     "indent": 0, "structured": false, "children": []}
  ],
  "unassociated_code": [{"start": 1, "end": 1}],
  "stats": { "comment_percentage": 0.31, "comment_lines": 800,
             "code_lines": 1500, "blank_lines": 200, "mixed_lines": 70,
             "section_candidate_count": 421, ... }
}
```

Field names are a proposal; the invariants are: ranges and titles
are carried (verifiable in tests), `supported: false` + empty
`sections` for an unsupported language, and **no faked `start_byte`/
`end_byte`** (Module B has none by design — see §1.3). The `stats`
block is Module C's `CommentStatistics` serialized as-is.

**Stats on stderr.** With `--stats`, print Module C's summary to
stderr the way `run_outline` prints `render_stats_line` — candidate
count + comment percentage. (Whether the text header should also
carry the percentage is a §6 question.)

### 2.4 Nesting: flat by default; `--tree` reuses gev's combined rule

- Flat (default) = Module B's candidates in source order. This is
  the codegos default and needs no new code beyond the entry point
  + renderer.
- `--tree` = the combined rule from `tui/src/comments.rs::nest`
  (physical depth dominates → indent ties → numbered labels), which
  needs the physical (structural) outline as the container
  reference — the CLI can build it with the existing `outline_text`
  and pass it in, exactly as gev does at load.
- Implementation choice (needs Jo's call, §6): **move `nest()` (and
  its helpers `container_path`, `frame_closes`, `numbered_level`,
  `effective_indent`, `candidate_section`) from `tui/src/comments.rs`
  into the rrg library** (e.g. `src/extract/nest.rs`, re-exported
  from `src/extract/mod.rs`), with its unit tests moving along, so
  the CLI and gev share one implementation; gev then calls the
  library version and deletes its copy. Duplicating the ~200-line
  rule in the CLI is the alternative and is NOT recommended — two
  copies of a subtle rule will drift. If Jo prefers zero gev churn,
  ship flat-only first and add `--tree` in a second step once the
  move is approved.

### 2.5 Renderer reuse vs a dedicated renderer

Two ways to emit the output; recommend the second:

- (a) **Synthetic `Section` tree + existing renderers.** gev already
  maps each candidate to `Section::new("comment", title, start, end)`
  (`candidate_section`). The CLI could build the same synthetic tree
  plus a `FileOutline` and call `render_outline_text_with_source` /
  `render_outline_json` verbatim. Problem: `FileOutline` requires a
  `Tier` (treesitter/profile/generic — none of which describes a
  comment outline) and a `Stats` computed from sections; faking
  either pollutes the structural model and JSON (`"tier":
  "generic"` on a comment outline would be a lie). It would also
  need a new `Tier` variant, touching model/JSON/tests.
- (b) **Dedicated renderer in `src/output.rs`** (`render_comment_
  text`, `render_comment_json`, ~100–150 lines) mirroring the
  existing idioms (padded range column, `|` separator, same JSON
  top-level shape) but operating directly on `CommentExtraction` +
  `CommentStatistics` (+ the nested synthetic tree when `--tree`).
  No `Section` model change, no fake tier, no gev change for the
  flat path. **Recommended.**

### 2.6 Input handling (reuse, don't re-invent)

- Single file first (`rrg comments <PATH>`), like `line`. Multiple
  paths / directory walking (via the existing `collect_files`) is a
  follow-up; decide with Jo (§6).
- Load with the existing `load_text_file` (size limit, binary check,
  lossy UTF-8) and resolve the language with the existing detection
  (`detect_with_content`, `--lang` override via `from_name`) so the
  language id fed to `SourceInput` matches what the rest of rrg
  uses; pass the path as `SourceInput::with_path` so extension
  fallback works when no language is forced.
- Unsupported language: exit 0 with empty sections + a stderr
  notice ("no comment profile for {lang}") is the gev-consistent
  behaviour; exit 1 is the alternative. Jo's call (§6).
- The `m`-gate's "≥ 3 candidates" refusal is TUI-only; the CLI
  prints whatever candidates exist, including 0–2 (with the notice
  above when 0). Confirm with Jo (§6).

## 3. Language coverage

Module B's `syntax_for` supports (by canonical id; extension
fallback in `language_for_extension`): python, shell (sh/bash/zsh),
powershell (ps1/psm1/psd1, `<# #>` blocks), ruby (incl. `=begin/
=end`), perl, r, yaml, toml, make, cmake, dockerfile, ini, julia
(`#=`/`=#`, nested), rust (nested `/* */`, raw strings), go, javascript,
typescript (+ `tsx` adapter), c, cpp, java, csharp, dart, kotlin,
swift, scala, php (`//` + `#`), haskell (`--`, `{- -}`, nested),
lua (`--`, `--[[ ]]`), sql (`--`), css (block-only), scss/less
(adapter: C markers + JS string profile), html/xml (`<!-- -->`),
tex (`%`), matlab (`%`, `%{ %}`), `m` (Objective-C + MATLAB union),
clojure/lisp/elisp/scheme (`;`).

Weak or wrong spots to verify, not assume:

- **css**: block-only — `//` lines are code, so candidates come
  only from `/* */`. A `//`-heavy .css file yields ~nothing.
- **html/xml**: `<!-- -->` only; the Html profile has no string
  handling (`string_start` returns `None`), so a `<!--` inside a
  JS string in inline `<script>` would be misread as a comment.
- **`m`**: union of Objective-C (`//`, `/* */`) and MATLAB (`%`,
  `%{ %}`) — a `%` line in an ObjC file is code but reads as a
  comment, and vice versa for `//` in MATLAB. Pathological only,
  but real.
- **perl**: lexed with the Ruby profile (string handling) — an
  approximation; Perl's quoting operators (`q{}`, `qq{}`, heredocs
  with interpolation) are not modelled.
- **Python docstrings**: triple-quoted strings are strings, not
  comments (both prototype and Module B agree) — a docstring-heavy
  Python file will have far fewer candidates than a naive reader
  expects. This is correct behaviour, but the verification files
  (§4) should include one such file so the count is seen, not
  assumed.
- **json, markdown, plain text**: NO profile → `supported: false`.
  (Module A Markdown was deliberately not ported.) `.md` files get
  the unsupported notice, not an outline. Whether that is acceptable
  or whether Markdown deserves a profile later is a §6 question.
- **yaml/toml/ini/dockerfile/cmake/make**: `#`-only, no block
  comments — fine, but a `#` inside a YAML quoted string is handled
  by the `HashStrings` profile's string tracking (verify on a real
  file in §4).
- **sql**: `--` only; `/* */` block comments in SQL are NOT in the
  profile (check: the `sql` arm has `block_pairs: &[]`) — a real gap
  to note in verification.
- **shell/powershell `#`**: only counts when preceded by
  start-of-line or `space/tab/;/|/&/(/)/{/}` — `#` inside a word is
  not a comment. Good, but verify against pp.ps1's `#` usage.

## 4. Testing plan

### 4.1 Baseline (already verified, §0 — re-run at the end)

`cargo test --all` in the worktree root (rrg: 259 tests) plus
`cargo test` in `tui/` (313 lib + 7 main + 2 golden). The
implementation must leave exactly the one pre-existing golden
failure (`golden_dump_outputs`, stale pp.ps1 golden) and add no new
failures. Do not regenerate goldens.

### 4.2 New tests (implementation step)

- **Unit tests** (in `src/cli.rs` tests or a new `src/comments_cli.rs`
  test module): language resolution incl. `--lang` override and
  extension fallback; unsupported language → `supported: false`,
  empty sections; unassociated ranges present and non-overlapping
  with candidate ranges; JSON shape carries ranges + titles +
  stats; dedent-stop and leading-code cases from Module B's own
  tests (`leading_code_is_not_attributed_to_first_candidate`,
  `trailing_comments_are_not_blocks`) surfaced through the CLI
  layer.
- **CLI integration tests** in `tests/cli.rs` style (spawn the built
  binary via `CARGO_BIN_EXE_rrg`, per-test temp dirs): text output
  on a small fixture (exact rows), `--json` output (parse and check
  ranges/titles/stats), `--tree` nesting on a fixture with numbered
  labels, unsupported file (`.json`), empty file, comment-only file,
  CRLF file (normalization), exit codes (0 success, 2 usage on
  missing path arg).
- If `nest()` moves into the library (§2.4), its unit tests move
  from `tui/src/comments.rs` with it, unchanged in intent.

### 4.3 Real-file verification (implementation step)

Run `rrg comments` (text + `--json`) on:

| File | What to check |
|---|---|
| `~/workspace/powerpath/pp.ps1` (2,570 lines) | **Sanity anchor: 421 section candidates** (port commit 42181e6). The CLI count must equal 421. Spot-check: file-header block 1–19, `param(` L2–84, the `T1\|…` numbered regions, `#endregion` lines not becoming sections. |
| `~/workspace/powerpath/dsa.ps1` | Count (record, do not pre-judge); spot-check the ValidateScript `{` param block and the `$DefaultColors` hashtable region. |
| `~/workspace/powerpath/asd.ps1` | Count; spot-check multi-line ValidateSet parameters. |
| A Rust file, e.g. `src/model.rs` | `//` + `///` + `//!` handling; doc comments become candidates or not per the rules; check `///` doc lines are not double-counted. |
| A Python file, e.g. `~/workspace/flag-prototype/comment_scan.py` itself | `#` handling; docstring (the module docstring) NOT producing candidates; string-contained `#` ignored. |
| A docstring-heavy Python file | Fewer candidates than naive expectation (§3) — confirm and note. |
| `.json` file | Unsupported path: notice + empty output. |
| Empty / comment-only / CRLF variants | Edge behaviour, no panics. |

**Discrepancy to resolve during verification, not now:** the
prototype's docstring claims **391** sections on pp.ps1 while
Module B yields **421** candidates. The two count different things
(grouping rules, title-less blocks, dedent-stop splitting,
`#region` handling) — the implementation step must explain the
delta (e.g. by diffing the two section lists on pp.ps1), not assume
either number is wrong. Do not quote either as "the" count until
that diff is done.

Also verify: JSON ranges/titles match the text rows exactly;
leading code appears in `unassociated_code` and in no candidate's
range; no candidate range overlaps another's; exit code 0 on all
real files.

## 5. The comparison step that comes AFTER (outline only — do not run)

Once the CLI comment outline lands, compare it to codecore and
codegos on the same files. Dimensions:

1. **Section counts** — rrg candidates vs codegos sections vs
   codecore sections (at matched depths) per file.
2. **Title fidelity** — first-sentence/80-char (rrg, prototype)
   vs raw block text (codegos) vs declaration text (codecore).
3. **Range semantics** — rrg `candidate.range` (header → associated
   code, dedent-stopped) vs codegos `[block a-b]` vs codecore
   declaration ranges; where unassociated code lands in each.
4. **Nesting rule** — gev combined rule (physical + indent +
   numbered labels) vs codegos indent tree vs codecore structure.
5. **Language coverage** — rrg ~40 ids vs codegos 3 vs codecore's
   per-language parsers (incl. which of the three handles a given
   file at all).
6. **Output formats** — text/JSON shape, token cost of the outline
   vs the file (E5-style ratio, refreshed — relevant to the
   token-savings question Jo raised 2026-12-05).
7. **Speed** — wall time on pp.ps1 / dsa.ps1 / asd.ps1.

Files: pp.ps1, dsa.ps1, asd.ps1 (comment-rich PowerShell), plus
Go/Python/Rust files from `~/workspace/4in1-test/` (the same example
in four languages) and codecore's testdb where useful. This step
needs the landed CLI; it is NOT part of this plan's implementation.

## 6. Open questions for Jo

1. **Interface name**: `rrg comments <file>` (recommended) vs
   `rrg comment` vs a `--comments` flag on the outline command?
2. **Nesting**: flat-only first, or `--tree` with gev's combined
   rule from the start? If `--tree`, may `nest()` move from
   `tui/src/comments.rs` into the rrg library so CLI and gev share
   one implementation (gev deletes its copy), or must gev stay
   untouched?
3. **Unassociated code**: footer list (recommended, §2.3) vs
   interleaved `code` rows vs omitted entirely (prototype's choice)?
4. **Thin files**: print candidates anyway when there are 0–2
   (recommended — the TUI's ≥3 gate stays TUI-only), or mirror the
   gate with a refusal + force flag?
5. **Unsupported language**: exit 0 + stderr notice + empty
   sections (recommended, gev-consistent) or exit 1?
6. **JSON schema**: the dedicated comment schema proposed in §2.3,
   or Section-shaped objects (kind/description/start/end/children)
   for maximal reuse with existing consumers?
7. **Multiple files / directories**: single file only for v1, or
   accept several paths / walk directories like the outline command?
8. **Stats in the text header**: should the text output carry the
   candidate count / comment percentage (gev's status line does),
   or stay rows-only with `--stats` on stderr?
9. **Hybrid view**: should the comment outline also appear inside
   the structural outline later (e.g. an option to interleave
   comment sections), or stay a strictly separate mode? (Related
   to the open TUI keep-childless-wrappers / "show everything"
   question.)
10. **Markdown**: `.md` has no comment profile (Module A not
    ported) — acceptable to report unsupported, or should Markdown
    headings become a comment-outline mode later?
11. **Title source**: Module B's title (first sentence, ≤80 chars)
    as-is, or an option to show the full first comment line?

## 7. Estimated scope and order

Files that would change (flat-first path):

| File | Change | Size (rough) |
|---|---|---|
| `src/cli.rs` | New `Command::Comments { path }` variant, `run_comments`, arg wiring, language detection → `SourceInput`; fix the stale `get` usage string (§2.1) | ~150–250 lines |
| `src/output.rs` | `render_comment_text` + `render_comment_json` (dedicated renderer, §2.5b) | ~100–150 lines |
| `tests/cli.rs` | Integration tests: text/JSON/tree/unsupported/edge cases | ~100 lines |
| `src/cli.rs` (tests) or new test module | Unit tests for the glue | ~50–80 lines |
| `README.md` / `ASSUMPTIONS.md` | Document the subcommand, its output contract, unsupported-language behaviour | small |
| `src/extract/nest.rs` + `tui/src/comments.rs` | ONLY if `--tree` with the shared rule is approved (§2.4): move `nest()` + helpers + tests into the library; gev calls the library version | ~200 lines moved, ~0 net new |

No new dependencies. No `Section` model change. No change to the
structural outline, `line`, or `find`. No gev change on the
flat-first path.

Order of steps:

1. Jo answers §6 (at minimum Q1, Q2, Q3, Q5 — the rest have
   recommended defaults and can ride).
2. CLI entry point + text output (flat), wired to Module B via
   `load_text_file` + detection.
3. JSON output + `--stats` stderr line.
4. Real-file verification (§4.3), including the 421 anchor and the
   421-vs-391 explanation.
5. `--tree` nesting (only after the `nest()`-move decision).
6. Full suite re-run (rrg + tui), docs update, commit on
   `feature/comments-outline`, no push.
7. Comparison to codecore/codegos (§5) as a separate step after
   this lands.

## Jo's decisions (2026-12-05 18:49 CST)

Jo answered the plan questions. These override the plan's recommendations where they differ.

- **Interface (Q1): flag `--comments`** — not a subcommand. `rrg --comments <file>`. The flag goes on the outline command.
- **Depth/nesting (Q2): needed, match the TUI.** Use gev's combined rule (physical + indent + numbered labels). Technical decision (move `nest()` into the library vs duplicate) left to Hana — decision: move `nest()` into the rrg library (e.g. `src/extract/nest.rs`) so CLI and gev share one implementation; gev calls the library version.
- **Unassociated code (Q3): do not show it.** The comment outline prints comments only. No footer list, no interleaved code rows. At least not at the top level — omit entirely.
- **Unsupported language (Q5): notice the user it's not supported yet.** Print a stderr notice; output an empty comment section; exit 0 (the structural outline still succeeds).
- **Multiple files (Q7): support multiple files.** The flag composes with the existing multi-file / directory-walking outline command.
- **Stats (Q8): no comment percentages or counts.** Omit Module C stats from the output entirely (no stats block in JSON, no `--stats` line for comments).
- **Hybrid view (Q9): append the comment outline to the structural outline as a separate section when the flag is on.** The flag does NOT replace the structural outline; it appends the comment outline after it as its own section. This overrides the plan's "separate mode" recommendation.
- **Markdown (Q10): route .md files to the Markdown engine.** Do not report unsupported for Markdown; use the existing Markdown outline logic (headings) for the comment section.
- **Not answered (use plan defaults):** Q4 thin files (print whatever candidates exist, including 0–2; the TUI's ≥3 gate stays TUI-only). Q6 JSON schema (design it for the hybrid append; no stats). Q11 title source (Module B's title as-is).
- **`get` command:** Jo notes they thought `get` was removed long ago; the stale usage-string mention is not an issue. Do not fix it.
