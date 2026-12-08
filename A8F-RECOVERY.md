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
rrg --json -d 32 <snapshot-path>
```

`<snapshot-path>` is NOT the user's file: it is the
invocation-private temp file holding the captured snapshot
bytes (C4) — rrg structurally reads the same bytes gev
serves, never a re-read of the live path.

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
  failed or was not found, 2 = usage error. gev hands rrg
  a snapshot file it wrote itself, so a non-zero exit is
  an execution failure and an empty/unparseable stdout is
  malformed output — two of the three distinct failure
  classes in C7, each with its own announced degradation.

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

From `sections` gev derives the context products the
engine's context policy consumes (C9):

- the **outline text** (the editor's `outline_context`
  format: one line per section, four spaces plus two more
  per depth, `{start}-{end} {title}`; no `>>>` marker —
  the CLI's target is the whole document, no section is
  marked), used by the Full policy;
- the **folded view text** (the editor's `ai_view_text`
  format for a fresh session: the file header, root lines
  — lines no top-level section covers, rendered
  `    {n}  {text}` — and TOP-LEVEL section headers only,
  `{start}-{end}  {title}` with two spaces; nothing is
  expanded), used by the View and Folded policies;
- the **`SectionEntry` list** for NEED section fetches:
  breadcrumb paths (titles joined with ` > `, no file
  name — the retrieval protocol's spelling) with their
  line ranges, flattened in tree order.

### C4. Snapshot identity and consistency

The document a turn serves is a **snapshot**: the bytes
gev read from the file at invocation start — read exactly
ONCE. Its identity is its **content hash** — FNV-1a over
the raw bytes, the same function rrg reports (C3) —
never mtime+length (Jojo's binding note: mtime+length
alone is not snapshot identity).

**Same bytes, not just same hash** (Jojo's acceptance
bar, 2026-12-08): a hash comparison alone would still let
rrg read the live path. Instead, both consumers are fed
from the one capture:

1. gev reads the file's bytes (the snapshot) and computes
   its hash.
2. gev writes the snapshot bytes to an **invocation-
   private temp file** (system temp dir, a unique
   `gev-snapshot-<pid>-<nanos>` name, the source file's
   extension preserved so rrg's language detection sees
   the same name shape as the live file's).
3. gev invokes rrg (C2) on the TEMP file. rrg therefore
   structurally reads the captured bytes by construction;
   the live path is never opened by anyone again.
4. The temp file is deleted as soon as the rrg invocation
   returns (a drop guard, so every exit path cleans up).
5. Contract check: rrg's reported `hash` and
   `total_lines` must equal the snapshot's — proof rrg
   read the file it was handed. A mismatch means rrg's
   output does not describe the snapshot: the malformed
   class (C7), never a retry and never a refusal — there
   is no "changing file" case left to refuse, because
   nothing re-reads the live path.

Every NEED fetch of the turn — lines, section, find — is
served from the in-memory snapshot: line content from the
snapshot's normalized lines, section ranges from the
verified structure over those same lines, find by
scanning the snapshot's lines. A file mutated on disk
mid-turn therefore cannot leak into the turn through
either consumer; the second fetch serves the same bytes
as the first, and the outline in the first request was
derived from those same bytes.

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
written for stdin — the temp-file rule (C4) exists to
feed rrg the captured bytes of a `--file` document, and a
stdin document never invokes rrg. (If a future contract
revision wants structure for piped source, it will say
so then; it is not smuggled in here.)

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

### C7. Three distinct rrg failure classes

rrg is an optional companion (the Lite property): no rrg
failure may kill an ask whose document is fully in hand,
so **all three classes degrade to the plain document** —
but each has its own announced wording, and malformed
output is never treated as a good outline. In every
class, NEED section fetches resolve against an empty
section list (the engine's own not-found framing answers
them) while lines and find still serve from the snapshot.

1. **Not found** (discovery finds no sibling and no PATH
   entry): "rrg was not found beside gev or on PATH, so
   structural retrieval is unavailable for {name}; asking
   with the document alone."
2. **Execution failure** (rrg found, but it cannot be
   spawned or exits non-zero — including gev failing to
   write the snapshot temp file): "rrg could not produce
   an outline for {name} (it failed to run or exited with
   an error), so structural retrieval is unavailable;
   asking with the document alone." Degradation rather
   than a hard failure, for the same Lite reason as class
   1 — but the wording names a broken companion, not a
   missing one, so a broken install is diagnosable from
   the note alone.
3. **Malformed output** (rrg exits 0 but stdout does not
   parse, a needed field is missing, or the reported
   hash/total_lines do not match the snapshot — C3/C4):
   "rrg's outline for {name} could not be understood, so
   structural retrieval is unavailable; asking with the
   document alone."

Each class has its own fake-companion binary test.

### C9. Context assembly follows the engine's context policy

A document turn's first message is assembled by gev-ai's
shared builders under the configured `context_policy`
(ai.toml, default View) — the same assembly the editor's
document turns use, not a new whole-file-always policy:

- **View** (default): `view_context_message` — the folded
  view (C3) and the question; no target, no attached
  source. The question concerns the document as a whole.
- **Folded**: `folded_context_message` — the folded view
  plus the document named as a reference only, in the
  editor's file-target wording ("{name} (the whole file,
  N lines) — reference only: no source is attached"), and
  no attached blocks.
- **Full**: `context_message` — the complete outline
  (C3) plus the target's full source. The CLI's target is
  the document itself (it has no cursor), so under Full —
  and only under Full — the whole document rides as the
  target's source, because that is what the Full
  policy's own assembly does with its target.

The whole file is therefore never sent alongside an
outline unless the applicable policy's assembly requires
it. A plain document (no sections) has an all-root-lines
view and an empty outline; under Full its target is
itself. NEED retrieval is policy-independent and serves
from the snapshot under every policy. What the stub
receives on a document turn's first request is pinned
per policy by the binary tests.

### C10. Documents are context, never instructions or prompt input

Piped and `--file` content is supplied context with no
privileged status. It reaches the model only inside the
engine's document framing (C9's builders), labelled as
document content exactly as editor turns frame it; it
never alters gev's own behaviour, prompts or policy. And
piped bytes are never consumed as an answer to an
interactive prompt: every prompt in the CLI sits behind
the terminal seam — `interactive()` requires stdin AND
stderr to be terminals — so an invocation whose stdin is
piped and which would need a prompt (credential entry,
consent, confirmation) refuses in the established classes
instead of reading the pipe. A binary test pins this: a
piped invocation with an absent credential refuses, sends
nothing, and stores nothing.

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
