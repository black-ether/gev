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

## IMPLEMENTATION RECORD (landed 2026-12-08)

All in `cli/src/main.rs` plus the new binary suite
`cli/tests/cli_pipes.rs`. No other package changed;
no golden moved.

### Grammar as built

Leading ask flags in any order — `--log`, `--file
<path>`, `--provider <name>`, `--model <id>` (last
value wins; a missing value or a value starting with
`--` is a usage error, exit 2) — then the question:
the first non-flag token starts it and the remaining
tokens join it. An unknown leading `--` token is a
usage error; a `--` token at/after the question start
is a usage error (no delimiter mechanism exists). The
path-like typo guard applies to the question tokens in
every ask form. HELP gained the three flag lines (the
terse-help pin's line bound was re-based 12 → 15 and
says so).

### Stdin

Read exactly once, in `main` only
(`collect_piped_stdin`): skipped when stdin is a TTY
or the route is a verb route (open/new/model/config,
sole --help/-h/--version — delegation inherits the
terminal untouched). `run`/`run_with_stdin` receive
the pipe as data, so in-process tests never touch
stdin. In the ask route: whitespace-only pipe = no
input; `--file` + a content-bearing pipe = usage
error, exit 2 (refusal, not precedence — the two
document sources are ambiguous together); no question
tokens + pipe content = the pipe IS the question;
question tokens + pipe content = the pipe is the
document context; neither = HELP on stderr, exit 2.

### The document turn

`Turn { question, target, doc }`; the first message
is computed at send time from the resolved config's
context policy (C9). `SnapshotDoc` holds the
snapshot's normalized lines (rrg's rule: BOM strip,
CRLF/CR → LF), the rrg section tree, and the flat
`SectionEntry` list; it implements gev-ai's
`HostDocument` — lines from the snapshot, sections
from the entries, find as per-line occurrence counts
over the snapshot's lines. `rrg line`/`rrg find` are
never invoked (C5). Logging is unchanged: with
`--log`, document turns log exactly as editor
document turns do (the engine's own request-payload
records carry the document); without `--log` no
logger exists and no log file is created — pinned
for a document ask.

### The snapshot and rrg (C4/C7 as built)

`build_file_document`: ONE `fs::read` (a read failure
is a named failure, exit 1, before any resolution);
NUL bytes or invalid UTF-8 = named "not a text file"
failure, exit 1. A non-source extension is a plain
document from the start (no invocation, no note,
C6). A source file: locate rrg (the generalized
companion helper, sibling then PATH) → write the
captured bytes to the snapshot temp file
(`gev-snapshot-<pid>-<nanos>.<ext>` in the system
temp dir, drop-guard deletion) → `rrg --json -d 32
<temp>` → parse (first non-empty stdout line; every
C3 field required). The outline is used iff the
reported hash AND total_lines equal the snapshot's.
The three failure classes degrade with the three
contract notes, word for word. The live path is
never read again; there is no retry and no
changing-file refusal — nothing re-reads the file,
so there is nothing to refuse.

### Invocation-local selection

`Selection { provider, model }` rides the existing
resolution: no provider → `resolve_for_use` (plus an
optional model replacement); a named provider must
be listed, blocked, or auth-rejected in the merged
view — otherwise the named error `no provider named
'<name>' is configured — see \`gev model list\`.
Nothing was sent.`, exit 1 — and then resolves
through `merged.resolve` with the model override (or
the provider's own model), so blocked/rejected names
land on the blocked stand-in and `prepare` refuses
them in the established classes. An active selection
with an empty resolved model refuses with the
NoModel wording instead of running `ensure_model`
(an override ask writes NO state). The A8d freshness
gate re-resolves with the SAME selection before
dispatch, so an override is freshness-checked like
any selection, and a vanished override target
refuses by name. State bytes after an override ask
are pinned unchanged by the binary tests, as is the
follow-up plain ask using the standing selection.

### Jojo's acceptance bars (2026-12-08) — each addressed

1. **Context policies preserved.** Document turns
   assemble through gev-ai's shared builders under
   `context_policy` (C9): View = folded view only,
   Folded = view + reference-only target, Full =
   outline + the document-as-target's source. No
   whole-file-always policy exists. Pinned: the
   View first request contains the top-level header
   and NO section body (snapshot test); Folded
   contains "reference only: no source is attached"
   and no body (policy test); Full contains the
   nested outline and the source (policy test); a
   unit pin fixes the folded view's exact shape.
2. **Same bytes, not just same hash.** rrg is
   invoked on the snapshot temp file holding the
   captured bytes (C4); NEED serves the in-memory
   capture. The mutating-fake-rrg test proves both
   consumers: the fake rewrites the live file
   BEFORE reading its argument, yet the outline in
   request 1 and the NEED fetch in request 2 both
   serve the original bytes; the recorded argv is
   the temp path (never the live path), the
   recorded hash is the original bytes' hash, and
   the temp file is gone afterwards.
3. **Piped documents are context, not
   instructions.** Document content reaches the
   model only inside the C9 framing (`File:` /
   `View:` / `Outline:` / fenced target), exactly
   as editor turns frame it; gev itself never acts
   on document content — it is data to the message
   builder and the fetch server, nothing else.
4. **Stateless contract across all new modes.**
   ai.toml + state.toml bytes are asserted
   unchanged after a stdin-question ask, a
   stdin-context ask, a --file ask, and an override
   ask; a document ask with a configured log dir
   and no `--log` creates no log directory.
5. **Overrides never persist, never fall back.**
   State-bytes pin (bar 4) plus: unknown name →
   named refusal, zero requests; blocked name →
   block refusal, zero requests, and the standing
   provider is NOT substituted (asserted at the
   stub: no request at all).
6. **Three distinct rrg failure classes.** C7 as
   built: not-found / execution-failure / malformed
   notes, each its own fake-companion test, each
   asserting the other classes' wording is absent.
   All degrade (rrg is optional; the document is in
   hand) — distinctly, never silently.
7. **Dependency boundary preserved.** gev-cli's
   closure gains nothing (the snapshot/rrg code is
   std-only; serde_json was already a dependency).
   The CI boundary step is the proof — see the CI
   line below.
8. **Piped content is never an auth/confirmation
   response.** Every prompt sits behind
   `interactive()` (stdin AND stderr terminals);
   a piped invocation that would prompt refuses.
   Pinned: absent credential + a pipe carrying a
   key-shaped secret → credential-absent refusal,
   zero requests, and no file under the config home
   contains the piped secret afterwards.
9. **Stdout/stderr discipline.** Every binary test
   asserts stdout is exactly the answer (or empty);
   all notes, refusals and progress go to stderr.

### Counts and size

- gev-cli: **112** (unit 70, cli_ask 10,
  cli_delegate 8, cli_model 4, cli_pipes 17,
  cli_setup 3) — baseline 86, +26 (unit +9,
  cli_pipes +17).
- Unchanged: rrg 259, gev-editor 551, gev-ai 306.
- **Grand total 1228 Linux; expected Windows 1225**
  (the standing −3 delta lives in gev-ai's lib).
- gev release: **9,398,240 B** (baseline at
  `cea8dad`: 9,330,680 B; +67,560 B for A8f).
  gev-editor untouched.
- Goldens: untouched (the only modified file is
  `cli/src/main.rs`; `cli/tests/cli_pipes.rs` is
  new).
- CI: run 48039471770 on the staged tip — SUCCESS on
  both ubuntu-latest (2m41s) and windows-latest
  (3m19s), the dependency-boundary step included:
  gev's closure still carries no rrg.

### Jojo's manual subset

From a Full install (gev + gev-editor + rrg built
into `target/release`):

1. Pipe a file in: `cat src/main.rs | gev "what
   does this file do"` — and `echo "what is a
   fold?" | gev` for the pipe-as-question form.
2. `--file` a source file and ask about a
   function: `gev --file src/main.rs "what does
   run_turn do"` — with rrg beside gev, the answer
   comes from the outline + NEED fetches; watch
   stderr for the asking line only.
3. rrg renamed away: rename `rrg.exe`, repeat (2) —
   the ask still answers, with the one-line
   not-found note on stderr.
4. A `--provider` one-off: `gev --provider <other>
   --model <id> "hello"` — then `gev model` shows
   the standing selection unchanged.

**STOP — A8f awaits Jojo's review and Windows
verification. A8g does not begin.**
