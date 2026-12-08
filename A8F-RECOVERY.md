# A8F-RECOVERY — Pipes and document context for the lightweight `gev`

Checkpoint A8f of the A8 plan (Revision 2, §R4/A8f), on
`wip/a8f-checkpoint` from the A8e tip `cea8dad` (grand total
1202 Linux / 1199 expected Windows: rrg 259, gev-editor 551,
gev-ai 306, gev-cli 86). Baseline for this checkpoint's
measurements: gev release 9,330,680 B (A8e follow-up 3).

**This file opens with the subprocess contract, written
before any retrieval code** (the plan's contract-first rule:
R4/A8f settles the rrg subprocess contract and the
file-snapshot consistency rule before implementation). The
implementation sections follow after the contract.

---

## THE RRG SUBPROCESS CONTRACT (defined before implementation)

### C1. Discovery

`rrg` is a companion executable, discovered exactly as
`gev-editor` is (A8c): **sibling of the running `gev`
first** (the directory of `std::env::current_exe()`), then
each `PATH` directory in order. The file name is `rrg`
(`rrg.exe` on Windows). Discovery is the same pure helper
shape as the editor's (`locate_companion_from` over an exe
dir + PATH value), so precedence is unit-testable without a
process. No environment override is introduced (the A8c
rule for companions stands).

### C2. The one invocation

gev invokes rrg **exactly once per document turn**, at
invocation start, only for a `--file` document whose
extension marks it as a source file (C6), and only in this
argv form:

```
rrg --json -d 32 <path>
```

- argv array through `std::process::Command` — never a
  shell (the A8c no-shell source pin covers the whole
  `cli/` package, this call included). No `--` separator:
  rrg's clap grammar misroutes the path after `--`
  (verified against the real binary at contract time:
  `rrg --json -- nested.rs` reports the file not found),
  so the path travels as the final positional argument,
  exactly as a user would type it.
- `-d 32`: the JSON outline prunes sections below the
  requested depth, so the depth is set far beyond any real
  file's nesting; structure nested deeper than 32 levels is
  outside this contract (ancestors still resolve).
- stdin of the child is null; stdout is captured (it is
  the contract payload); stderr is captured and used only
  for diagnostics in gev's own failure notes — never
  forwarded into the conversation or onto gev's stdout.
- Exit codes (rrg's published convention): 0 = outlined
  (a *skipped* file — e.g. binary — also exits 0 with an
  empty stdout and a NOTICE on stderr), 1 = the file
  failed or was not found, 2 = usage error. gev passes a
  path it has already read successfully itself, so 1/2 or
  an empty/unparseable stdout all mean the same thing to
  gev: **no structure from rrg** — the turn degrades to the
  plain document (C7), with the degradation announced. The
  one exception is a hash mismatch (C4), which is a
  statement about the file, not about rrg.

### C3. The output shape gev parses

stdout carries one single-line JSON object (the
`render_outline_json` shape of rrg 0.1.0, this repo's
version — the contract is pinned against this repo's rrg;
gev checks the fields it needs and treats a shape missing
any of them as no-structure, C7). gev reads exactly:

- `hash` (string): FNV-1a 64-bit over the file's **raw
  bytes**, rendered as the first 6 hex chars of the
  16-digit hex form (rrg's `fnv1a_hex`). This is the
  snapshot identity (C4).
- `lang` (string): the language id (`rust`, `markdown`,
  `text`, …) — used as the context message's language and
  fence label.
- `total_lines` (number): the line count under rrg's
  normalization (BOM stripped, CRLF/CR unified to LF,
  split, no phantom trailing line). gev normalizes its
  snapshot lines by the identical rule, so section line
  ranges and gev's lines are one coordinate system.
- `sections` (array, recursive): each entry's
  `description` (string; the section title, falling back
  to `kind` when empty — the editor's `section_title`
  rule), `kind` (string), `start_line` / `end_line`
  (numbers, 1-based inclusive), and `children` (array,
  same shape). Everything else in the object (`stats`,
  `tier`, byte spans, members, comments) is rrg's own
  business and gev does not read it.

From `sections` gev derives both context products:

- the **folded outline text** for the first message,
  rendered in the editor's `outline_context` format (one
  line per section: four spaces, two more per depth,
  `{start}-{end}  {title}`; no `>>>` marker — the CLI's
  target is the whole document, no section is marked);
- the **`SectionEntry` list** for NEED section fetches:
  breadcrumb paths (titles joined with ` > `, no file
  name — the retrieval protocol's spelling) with their
  line ranges, flattened in tree order.

### C4. Snapshot identity and consistency

The document a turn serves is a **snapshot**: the bytes
gev read from the file at invocation start. Its identity
is its **content hash** — FNV-1a over the raw bytes, the
same function rrg reports (C3) — never mtime+length
(Jojo's binding note: mtime+length alone is not snapshot
identity).

Consistency procedure for a `--file` structural turn:

1. gev reads the file's bytes (the snapshot) and computes
   its hash.
2. gev invokes rrg (C2) on the path; rrg reads the file
   itself and reports the hash of what IT read.
3. **Hashes equal** → rrg's structure describes the
   snapshot bytes; the turn proceeds on the snapshot.
4. **Hashes differ** → the file changed between the two
   reads. gev re-reads the file (a new snapshot) and
   re-invokes rrg, **once**. Equal now → proceed on the
   new snapshot. Still different → **named refusal**,
   exit 1, no request sent: the file is changing under
   the invocation and no single snapshot can be
   certified. (This is the plan's "one retry then a named
   refusal on change", with the content hash as the
   change test in place of mtime/length.)

After the check, **the original path is never read
again**. Every NEED fetch of the turn — lines, section,
find — is served from the snapshot: line content from the
snapshot's normalized lines, section ranges from the
hash-verified structure over those same lines, find by
scanning the snapshot's lines. A file mutated on disk
mid-turn therefore cannot leak into the turn; the second
fetch serves the same bytes as the first.

### C5. NEED serving — what does NOT go through rrg

`rrg line` and `rrg find` are **not** invoked. Both would
re-read the file from disk at fetch time, which is
exactly what the snapshot rule (C4) forbids; and `find`'s
semantics differ (regex over rendered output vs. the
retrieval trait's per-occurrence substring matches over
lines). Line and find fetches are served from the
snapshot in-process, through the same `HostDocument`
trait the editor's panel document implements — the
engine's fetch framing, caps and labels are gev-ai's,
unchanged. rrg's contribution to a turn is structure
only (C3), obtained once, before the first request.

For a **stdin document** there is no path and no
extension, so there is nothing to invoke rrg against and
no structure to certify: the document is the in-memory
snapshot of the piped bytes, `section_entries` is empty,
and lines/find serve from it directly. No temp file is
written — the contract requires a path only where a
source file exists on disk, and a stdin document is not
one. (If a future contract revision wants structure for
piped source, a temp-file rule will be defined then; it
is not smuggled in here.)

### C6. Which documents are "source files"

A `--file` document takes the structural path iff its
extension (lowercased) is in the outline-supported set —
the same `KNOWN_EXTENSIONS` list the path-like guard
uses (one list, one place: it is the set that decides
outlineability, per R3.2). Any other `--file` (`.txt`,
`.log`, no extension, …) is a plain document from the
start: no rrg invocation, no degradation note (nothing
was promised). A stdin document is never a source file
(C5).

### C7. Fallbacks, all announced, none silent

- **rrg absent** (neither sibling nor PATH): the turn
  works as a plain document — whole-document target
  within the engine's cap, no section structure — with a
  one-line stderr note: structural retrieval is
  unavailable because rrg was not found. NEED section
  fetches for that invocation resolve against an empty
  section list (the engine's own not-found framing
  answers them); lines and find still serve from the
  snapshot. Never a hard failure.
- **rrg present but no structure** (non-zero exit, empty
  or unparseable stdout, a needed field missing — C2/C3):
  same plain-document turn, with a one-line stderr note
  that rrg's outline could not be used.
- **Hash mismatch after the one retry** (C4): NOT a
  fallback — a named refusal, exit 1, no request. A
  changing file is a correctness problem, not a
  degradation.

### C8. Version and identity assumptions

The contract assumes rrg as built from this repository
(0.1.0): the argv form (C2), the JSON fields (C3) and the
hash function (C3/C4) are this repo's rrg surface, pinned
by gev-side parser fixtures captured from the real binary
and by the fake-companion binary tests. gev links no part
of rrg: the CI dependency-boundary step over gev-cli's
resolved closure must still pass with `rrg` in its
forbidden set.

---

(Implementation record follows as the checkpoint lands.)
