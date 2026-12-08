# A8a.1 Recovery — the minimal standalone `gev` executable

Baseline: `windows-w5-verify` @ `6dee7c5` (A8a.0, accepted).
Checkpoint tip: see the staging commit on
`windows-w5-verify` / `wip/a8a1-checkpoint`.
A8b NOT begun — this checkpoint is Jojo's first
hands-on product gate.

## What landed

A new standalone package, `cli/` — package
`gev-cli` v0.1.0 (lockstep), bin-only, producing
the binary **`gev`**. Its manifest's only
dependency is `gev-ai = { path = "../ai" }` (plus
the same crate as a dev-dependency with the
`test-support` feature on, for fixture staging —
the ai package's own pattern; it enters no
release build). No other crates. No rrg
dependency: the recognised file-extension list
used by the path-like check is a small local list
in `cli/src/main.rs` (Jojo's binding note).

The ask host is the A6h second-host scenario with
a real main, over the A7e surface:

1. Resolve `ai.toml` / `state.toml` through
   gev-ai's shared `paths` home chain (the same
   `.config/gev` home gev-editor uses).
2. No `ai.toml` → named refusal (exit 1, stderr),
   pointing at gev-editor today and A8b for
   first-run setup. No prompting, no setup.
3. Fresh **checked** load of the AI slice (the
   A7f.2 S3 discipline): absent file = the empty
   slice is the truth; an I/O failure or invalid
   UTF-8 = unreliable → the ask refuses (exit 1)
   rather than resolving over stale security
   state. One honest limit, recorded: full
   document-level TOML-validity checking (the
   editor's `read_ai_slice_checked` third class)
   is not reachable through gev-ai's current
   public surface without naming the `toml`
   crate, which the one-line manifest forbids;
   a syntactically invalid TOML state file
   therefore degrades through `aistate::parse_ai`'s
   tolerant read (the empty slice) — the same
   behaviour as every other tolerant gev-ai host
   load. A public checked loader in gev-ai is the
   named fix if a later checkpoint wants parity.
4. `AiProviders::load_from` → `resolve_for_use`
   (the one snapshot assembly; removal blocks are
   part of the input). A blocked selection refuses
   before any session exists (exit 1, the block's
   reason on stderr, zero requests).
5. The installed gevcard store (when the
   persisted policy selects one) is attached to a
   `Session` over an empty `HostDocument`; the
   send's refusal classes surface as named stderr
   messages (credential absent / store unavailable
   / origin mismatch / insecure destination / no
   model / env key missing — each with its remedy
   where one exists). The soft-cap first send only
   arms the warning; a one-shot CLI has no second
   Enter, so it notes the estimate on stderr and
   sends again.
6. The turn is driven to `TurnEnded`; stdout
   carries **only** the committed Final answer
   (buffered whole — no streamed deltas, no NEED
   text), with a trailing newline added when the
   answer lacks one. Notices/errors go to stderr.
   Exit codes: 0 success, 1 runtime failure,
   2 usage error, 130 interrupted (by signal, the
   platform default — no handler is installed).

By construction the binary initialises no editor
machinery: it links gev-ai only, so there is no
editor code in it to initialise.

## Routing, as built (plan R3, as corrected)

Route order in `main`: (1) `--help`/`-h` and
`--version` as sole arguments (exit 0); (2) the
verbs `open`/`new`/`config` — **not implemented**
in this checkpoint: each is a usage error (exit
2) naming its checkpoint (`open`/`new` → A8c,
`config` → A8e) and the gev-editor interim;
(3) the `--` delimiter; (4) any other `--` flag
is a usage error; (5) the implicit ask.

- `gev "question"` — the PRIMARY AND ONLY direct
  AI invocation form. Multiple tokens join with
  single spaces.
- **The `ask` verb does not exist** (Jojo's
  correction during this checkpoint — see below).
- **`--` semantics (exact):** everything after a
  first-token `--` joins, token by token with
  single spaces, as the question text, and
  bypasses the path-like check entirely. It is
  the sole override for a question that would
  otherwise be rejected as path-like:
  `gev -- "what does foo.rs do?"`. A bare `gev --`
  is a usage error.
- **Path-like rejection (R3.2)**, before any
  config load or network: a single token
  containing `/` or `\`; a single token ending in
  a known source/config extension (the local
  list); a single token naming an existing file
  or directory; or two leading tokens that are
  both path-like. Rejection is exit 2, stderr
  naming the input and the hint (open it with
  `gev open <path>`, or put it after `--`).
  Accepted costs stand: `gev notes.md` is
  rejected even when the file does not exist, and
  a one-word question naming an existing file is
  rejected — both recovered by `--`.

## Jojo's correction: the `ask` verb is removed

During this checkpoint Jojo removed `gev ask`
from the design: it existed only to resolve
ambiguity with legacy implicit editor routing,
which is no longer preserved, and the grammar
carries no redundant aliases. The first WIP
implementation included an `ask` verb; it was
removed before staging (routing, `--help`, the
rejection hint, and the tests all updated; a
`there_is_no_ask_verb` pin and a binary-level
delimiter-bypass test replace the ask tests).
The A8 plan Revision 2 is amended by this
correction (the plan document is amended
separately; this note is the checkpoint record).

A process note, recorded plainly: the first WIP
commit briefly tracked `cli/target/` build
artifacts (the new package had no `.gitignore`
yet). That history never reached the remote —
the push failed on the payload — and the branch
was rebuilt clean before staging: `cli/` carries
the same `/target/` `.gitignore` as `ai/` and
`tui/`, and the staged history contains no build
artifacts.

## Measurements (Linux, this machine, at the tip)

- **`gev` release binary: 8,777,080 bytes**
  (`cli/target/release/gev`, fresh release build).
  The editor binary on disk for comparison:
  `gev-editor` 53,648,520 bytes — the lightweight
  executable is ~16% of the editor's size, as
  measured; no saving was promised in advance.
- **Resolved closure** (`cargo tree --prefix
  none --edges normal`, unique name+version,
  `(*)`-deduped by `sort -u`): gev-cli's tree is
  **160 entries** — gev-ai's own tree counted by
  the identical method is 159, and the diff
  between the two trees is exactly one line:
  `gev-cli` itself. So the CLI adds nothing to
  the engine's closure. Method note: the A7
  plan's "133 external" figure came from a
  scratch-manifest probe with a Linux-only
  resolution; the full-resolution method used
  here (and in CI's grep) counts platform
  subtrees (e.g. the keyring Linux zbus stack)
  and yields 158 external crates for gev-ai —
  the difference is the method, not drift:
  counted identically, gev-ai standalone and
  gev-cli's closure are the same set.
- **Boundary verified:** the corrected anchored
  grep (`^(rrg|gev|ratatui|crossterm|syntect) `
  plus `^tree-sitter($|-| )`) over gev-cli's
  resolved tree finds no forbidden crate;
  `gev-cli`/`gev-ai` lines do not false-positive
  (the trailing-space anchor). CI now enforces
  the same check for gev-cli and fails if
  `cargo tree` itself fails (`set -euo pipefail`,
  no masking).

## Counts (Linux, decomposed)

- root (rrg): **259** — unchanged
- tui (gev-editor): lib 516, bin 7, integration
  18 = **541** — unchanged
- ai (gev-ai): lib 277, integration 21 = **298**
  — unchanged
- cli (gev-cli): bin unit **9**, integration
  **7** = **16** — all new, named below
- **Grand total 1114** (1098 + 16)

Expected Windows grand total **1111**: the
established −3 platform delta lives in gev-ai's
lib (277 → 274); the gev-cli tests are
platform-neutral by construction (blocking
sockets, temp homes, HOME+USERPROFILE both set
for the child process).

New gev-cli tests — unit (in `src/main.rs`):
bare word is a question; separator token is
path-like; known-extension token is path-like;
existing-file token is path-like; two-path-token
shape vs sentence shapes; delimiter takes the
question verbatim; there is no ask verb;
open/new/config/unknown-flag/empty route as
usage errors; help and version are zero.
Integration (`tests/cli_ask.rs`, the real binary
against a blocking-socket stub + temp home):
end-to-end ask (Authorization asserted at the
stub, stdout byte-exact, zero dropped
connections); delimiter bypass; path-like
rejection before any request (zero stub
requests); no-configuration refusal; missing
stored credential refusal (zero requests);
removed-selected-provider block (zero requests,
no substitution); `--help`/`--version` at binary
level.

## CI

The workflow gains the fourth independent
package step (`cli`: `cargo test --all`) and the
gev-cli closure-boundary step, in their own
commit. The token's `workflow` scope is in
place; the run's result is reported with the
staging, not assumed.

## Hands-on instructions (Jojo's gate)

On Windows, from the repo root:

```powershell
cd cli
cargo build --release
# the binary lands at cli\target\release\gev.exe
.\target\release\gev.exe --version
.\target\release\gev.exe "what is the capital of France?"
.\target\release\gev.exe -- "what does foo.rs do?"
```

It reads the SAME `~/.config/gev` home as
gev-editor (on Windows: `%USERPROFILE%\.config\gev`)
— your existing providers and stored credentials
work as-is; nothing to configure for this gate.

## Explicitly NOT in this checkpoint

First-run setup and any key entry (A8b — no
terminal dependency was introduced; the crossterm
decision stays deferred to A8b); `open`/`new`
delegation (A8c); the `config` surface (A8e);
pipes, `--file`, invocation-local
`--provider`/`--model` (A8f); research-logging
parity (A8g — the CLI attaches no logger in this
checkpoint). A8b not begun.
