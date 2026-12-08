# A8c Recovery — companion integration: `gev open` / `gev new` delegate to gev-editor

Baseline: `windows-w5-verify` @ `1852160` (A8b + its
corrections). Checkpoint tip: see the staging commit on
`windows-w5-verify` / `wip/a8c-checkpoint`.
A8d NOT begun — this checkpoint stops for Jojo's review +
Windows verification.

## What landed

`gev` can now hand editor work to its companion. Two files
changed in the whole checkpoint — `cli/src/main.rs` and the
new `cli/tests/cli_delegate.rs`. The editor (`tui/`), gev-ai
(`ai/`) and rrg (root) are byte-untouched; the CLI gained no
dependency (`std::process` only); no merger of gev-editor
and rrg was attempted or prepared.

### Routing, as built

`open` and `new` are no longer usage errors:

- **`gev open …`** forwards everything after `open` to
  gev-editor **verbatim** — bare path, editor flags, several
  paths: gev-editor's own grammar takes over from there,
  exactly as if it had been invoked directly. `gev` adds and
  removes nothing.
- **`gev new <path>`** forwards the whole argv, which is
  exactly gev-editor's own `["new", <path>]` route (the
  editor's create-only-on-first-save semantics and its
  exactly-one-path arity rule are the editor's to enforce;
  its usage error propagates like any other exit code).

### Discovery: sibling first, then PATH

`locate_editor()` resolves `gev-editor` (+ `.exe` on
Windows) in this order:

1. **Sibling** — the directory of the running `gev`
   (`std::env::current_exe()`'s parent), where a Full bundle
   installs the two together.
2. **PATH** — each PATH directory, in order.

The lookup core (`locate_editor_from`) is pure over
(exe dir, PATH) and unit-pinned for precedence and for the
absent case. On failure it returns every candidate path it
checked, in order, and the error names them:

```
gev: gev-editor was not found, so the editor cannot be opened. Looked for: <sibling candidate>, <PATH candidates…>
gev: the editor ships in the Full edition — install gev-editor beside gev or on your PATH. Asking questions does not need it.
```

Exit **1** (a runtime failure, not a usage error), nothing
on stdout. No `GEV_EDITOR_PATH`-style override was
introduced (plan R3.3: a later, separate decision if
hands-on use demands one).

### Execution semantics

- `std::process::Command` with an argv array — **never a
  shell**, anywhere in the package; pinned by the
  source-boundary test `the_cli_source_never_invokes_a_shell`
  over `cli/src` (the A7 discipline). A path with spaces is
  one argv element end to end; there is no quoting layer.
- The child **inherits stdio untouched** — it is a terminal
  editor; `gev` does not capture, pipe, or raw-mode the
  terminal around it — and `gev` waits for it.
- **The exit code is propagated exactly**, including the
  editor's usage-error 2 and any other code (pinned for
  0, 2, 7). A spawn failure after a successful locate is a
  named stderr error, exit 1. A child with no exit code
  (Unix signal death) maps to the conventional 128+signal.
- **Ctrl+C:** the child runs in `gev`'s own process group
  (Unix) / console process group (Windows) — `gev` creates
  no new group — so the terminal delivers the interrupt to
  both processes; `gev`'s default disposition ends it too,
  and no code translation is needed or performed. This is
  the natural child-wait semantics, recorded here rather
  than engineered around.

## The dev-target-dirs reality, and how it is handled

As originally built, the two binaries were **not**
siblings in a dev tree: `gev` built into
`cli/target/release/` and gev-editor into
`tui/target/release/` (separate standalone packages,
separate target directories). Nothing in the
implementation or the tests assumed otherwise:

- The **tests construct the sibling case honestly**: each
  binary-level test copies the real `gev` binary (its
  path taken from Cargo's `CARGO_BIN_EXE_gev`, never
  from a layout assumption) into a scratch layout
  directory and plants (or deliberately withholds) the
  companion in the layout's sibling slot and/or its PATH
  directory. The companion is a stand-in — a twenty-line
  program compiled once per test run with the toolchain's
  own rustc — that records the argv it received (and its
  own path, so precedence is provable) to a file, and
  exits with a chosen code. A spaced path arriving split
  would appear as extra record lines; the record's own
  argc line cross-checks the count.
- The **manual run** originally exercised the sibling
  case by copying `gev.exe` beside `gev-editor.exe`.

**That copying chore is now gone** — see the follow-up
section at the end of this record (shared target dir,
Jojo's decision of 2026-12-08). The tests are unchanged
in method: constructed layouts keep precedence and the
absent case provable whatever sits beside the test
binary.

## Tests

gev-cli: **43** (was 32; +11, all platform-neutral by
construction — the Windows expectation grows by the same
11). Changed and new pins, by name:

**New unit pins** (`cli/src/main.rs`):
- `a_sibling_companion_beats_path`
- `path_is_the_fallback_when_there_is_no_sibling`
- `an_absent_companion_reports_where_it_looked`

**Changed unit pins:**
- `verbs_and_flags_route_as_usage_errors_in_this_checkpoint`
  → **renamed** `config_and_unknown_flags_route_as_usage_errors`:
  the `open`/`new` assertions are gone (they delegate to a
  real process now; binary-level pins own them), `config`
  and unknown-flag assertions unchanged.
- `help_is_terse_and_does_not_advertise_the_delimiter`:
  now asserts the `gev open <path>` / `gev new <path>`
  lines are listed (they were excluded while
  unimplemented) and its help line bound moves 10 → 12.
  The help text itself gained exactly the two one-liners,
  in the established terse style.

**New binary-level pins** (`cli/tests/cli_delegate.rs`, 8):
- `open_forwards_argv_verbatim_including_spaces` —
  `["some dir/my file.rs", "--compact", "plain.rs"]`
  arrives exactly; the spaced path is one argument.
- `new_forwards_as_new_plus_the_path` — the record is
  exactly `["new", "brand new.rs"]`.
- `exit_codes_propagate_exactly` — companion exits
  0 / 2 / 7, `gev` exits 0 / 2 / 7.
- `a_sibling_companion_beats_the_path_candidate` — the
  record's own exe path is the sibling plant, though a
  PATH plant also existed.
- `path_is_used_when_there_is_no_sibling`.
- `an_absent_companion_is_a_named_error` — both verbs:
  exit 1, stderr names gev-editor and the sibling
  directory it looked in, stdout empty.
- `the_cli_source_never_invokes_a_shell`.
- `lite_ask_works_with_no_companion_anywhere` — the
  Lite property: the layout's `gev` has no sibling and
  PATH is an empty directory, and an ask against the
  blocking-socket stub still succeeds with the stored
  credential (Bearer asserted at the stub, stdout
  byte-exact), with `--version` also green in the same
  environment.

**Counts, decomposed (Linux, this machine):**

| package | before | after |
|---|---|---|
| rrg (root) | 259 | 259 |
| gev-editor (tui) | 541 | 541 |
| gev-ai (ai) | 299 | 299 |
| gev-cli (cli) | 32 (unit 19, cli_ask 10, cli_setup 3) | **43** (unit 22, cli_ask 10, cli_delegate 8, cli_setup 3) |
| **grand total** | **1131** | **1142** |

Expected Windows grand total: **1139** (1128 + 11; the
established −3 platform delta is unchanged, living in
gev-ai's lib as before). Goldens untouched (no golden
file in the diff). `cargo check --all-targets` for
gev-cli shows no gev-cli warnings; the one warning in
the build is gev-ai's pre-existing `unused_mut` in
manage.rs, unchanged from baseline.

One environment note, recorded plainly: the very first
full-suite run of this checkpoint in this sandbox
showed a single transient failure —
`an_absent_companion_is_a_named_error` failed to spawn
its `gev` copy under the initial parallel compile load
(a process-spawn error, not an assertion). It has not
reproduced: the delegate target then passed 3×
consecutively, the full gev-cli suite 3× consecutively,
plus every later run in this checkpoint. No code was
changed in response; if it ever recurs on Windows it
will present as a spawn error at the same place, not
as a delegation misbehaviour.

**Footprint, measured:** `gev` release 9,110,936 B
(A8b follow-up: 9,097,864 B) = **+13,072 B** for the
delegation code. gev-ai closure unchanged (the CLI's
manifest is untouched — no new dependency of any kind).

**PTY:** the editor is untouched, so the standing AI
PTY smoke result (67/67 against gev-editor at A8a.0) is
cited, not re-run.

## Jojo's manual verification (Windows)

Since the follow-up below, all packages share one
target dir at the repo root: build both binaries and
they are **already siblings** in `target\release\` —
no copying.

```powershell
# from the repo root
cargo build --release --manifest-path cli\Cargo.toml   # target\release\gev.exe
cargo build --release --manifest-path tui\Cargo.toml   # target\release\gev-editor.exe
cd target\release
```

**Sibling arrangement** (the Full layout) — you are
already in it:

```powershell
.\gev.exe open <some file.rs>     # the editor opens on it
.\gev.exe new <a new file.rs>     # the editor's create route
.\gev.exe "what is the capital of France?"   # asking still works
```

**PATH arrangement:** copy `gev.exe` alone into a
scratch directory, run it from there, and put the
editor's directory on PATH for the session —

```powershell
$env:PATH = "$PWD;$env:PATH"      # while still in target\release
cd <a scratch dir holding only gev.exe>
.\gev.exe open <some file.rs>   # found via PATH
```

**Absent companion (Lite):** rename `gev-editor.exe`
away in `target\release` (or use the scratch dir
without the PATH addition) —

```powershell
.\gev.exe open <some file.rs>   # named error, exit 1, says where it looked
.\gev.exe "what is the capital of France?"   # still answers — Lite is intact
```

Exit-code spot check: quit the editor with a usage
error (e.g. `.\gev.exe open --bogus-flag` — the editor
rejects it) and confirm `$LASTEXITCODE` matches what
`.\gev-editor.exe --bogus-flag` gives directly (2).

---

## Follow-up (Jojo, 2026-12-08): shared target dir; companion download deferred to A9

Two rulings from Jojo's hands-on use of this checkpoint:

### 1. Shared Cargo target dir — DONE here

The per-package target dirs made the sibling
arrangement a copying chore. The repo root now carries
`.cargo/config.toml`:

```toml
[build]
target-dir = "target"
```

The relative form is deliberate: Cargo resolves a
relative path in a config file against the parent of
the `.cargo` directory holding the config, **not**
against the caller's working directory — so `target`
means `<repo>/target` from every package directory.
Verified empirically, two ways:

- `cargo metadata` run from the repo root and from
  `cli/`, `tui/` and `ai/` reports
  `target_directory = <repo>/target` in all four cases.
- A clean build (root `target/` deleted first) of all
  three binaries lands them side by side in
  `target/release/`:

  | binary | bytes |
  |---|---|
  | `gev` | 9,110,936 (byte-identical size to the A8c measurement above) |
  | `gev-editor` | 53,649,544 |
  | `rrg` | 44,583,168 |

The packages remain standalone (no workspace was
introduced); only build-output placement changed.
`.gitignore` already covered the root `/target/`, so
no ignore change was needed. The old per-package
target dirs are ignored build residue, left on disk
untouched; no live doc or script points at them
anymore (this record's manual section and the
dev-target-dirs section above were rewritten;
`cli/tests/cli_delegate.rs`'s header comment now
describes the shared layout and the tests'
cargo-reported binary path; the A8B clean-home manual
run now builds from the repo root). Historical A8a/A8b
records keep their then-accurate per-package paths as
past-tense measurements. Ether's local PTY smoke
harness (`~/workspace/rrg-tui-screenshots/pty_ai_smoke.py`,
not in this repo) now points at
`target/release/gev-editor`.

Full suites re-run from the shared dir: counts
unchanged — rrg 259, gev-editor 541, gev-ai 299,
gev-cli 43, **grand total 1142** (expected Windows
**1139**). The delegate tests pass against the new
layout via their cargo-reported binary paths, as
designed.

### 2. Companion download + `gev update` — DEFERRED to A9

The ideal end-state — `gev open` noticing gev-editor
is missing and offering to download it (y/n prompt),
plus a `gev update` verb — is **A9 packaging work**,
per Jojo's decision. There is no distribution to
download from during development, so none of it is
built now and nothing is published (the crates.io
hold until gev AI Phase 2 stands). Until A9, the
absent-companion behaviour is exactly what this
checkpoint built: a named error listing where it
looked, exit 1, Lite unaffected. Recorded likewise in
the plan (`rrg-a8-plan.md`, Revision 2 amendment 3).
