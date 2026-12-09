# A8a.0 Recovery — the editor executable rename (`gev` → `gev-editor`)

Baseline: `fe5fafe` (A7 closed/accepted). Branch line:
`wip/a8a0-checkpoint`, staged on `windows-w5-verify` at the same
tip. Commits: `a712cf1` (the rename), `f7da2b9` (docs),
`711e955` (usage-error hint, found by the sweep), this record.

A8 plan Revision 2 governs (R1/R2): the rename is mechanical —
the `[[bin]]` target only. The package name stays `gev`, the lib
stays `gev`, and no identity (config, state, credentials,
logging) derives from the binary name. **A8a.1 NOT begun.**

## The rename diff inventory

Eight files, 47 insertions / 46 deletions against `fe5fafe`:

- `tui/Cargo.toml` — `[[bin]] name = "gev"` → `"gev-editor"`.
  Package name, lib name, dependencies, features: untouched
  (including the pre-A7 direct `ureq`/`keyring` manifest lines —
  out of this checkpoint's mechanical scope per R2).
- `tui/tests/state_cli.rs` — `env!("CARGO_BIN_EXE_gev")` →
  `env!("CARGO_BIN_EXE_gev-editor")`; the spawn helper's expect
  message follows ("the gev-editor binary runs"). The test's
  assertions are **not** touched (see identity pins below).
- `.github/workflows/test.yml` — the step label `gev (tui
  package)` → `gev-editor (tui package)`; working directory and
  command unchanged. (Label-only workflow change; the VM token
  now carries the `workflow` scope, so it pushes normally.)
- `tui/src/help.rs` — `USAGE` and the help page's invocation
  lines name `gev-editor`; the module doc's `` `gev-editor
  --help` `` reference follows; the help test's usage assertion
  now pins `"usage: gev-editor"`. The page's line count is
  unchanged (the ≤45-line pin passes).
- `tui/src/main.rs` — the module doc-comment's usage block
  names `gev-editor` (comments only); the fatal-error prefix
  `gev: {e}` → `gev-editor: {e}`; and (commit `711e955`) the
  usage-error hint `try gev --help …` → `try gev-editor
  --help …`. No logic changed anywhere in the binary.
- `README.md`, `tui/README.md`, `docs/TECHNICAL.md` — the
  build/run instructions and command invocations name
  `gev-editor` (the build comment, the `new <path>`
  invocations, the tui README usage block, the TECHNICAL
  viewer invocation line).

## Reference classification (whole-repo sweep)

Every remaining `gev` reference in the repo was classified:

**Updated** — the binary-name references above: the `[[bin]]`
target, `CARGO_BIN_EXE_gev-editor`, the CI step label, help
USAGE + invocation lines + the usage assertion, the main.rs
doc usage block, the `gev-editor:` error prefix, the
`try gev-editor --help` hint, and the README/docs invocations.

**Deliberately unchanged**, by category:

- **Package and lib identity** — the tui package name `gev`,
  the lib name `gev`, every `gev::` path in source and tests,
  the dev-dependency self-reference (`gev = { path = "." }`),
  `cargo install gev` in `tui/README.md` (a package reference —
  the command is still literally correct), the CI header
  comment's package list and the boundary grep's `gev`
  alternative (both name the *package* in gev-ai's forbidden
  closure, which must keep matching it).
- **Configuration identity** — `.config/gev` everywhere
  (paths, tests, docs), `gevcard` (the keyring service and the
  storage subsystem), `gev-ai` and its contents. The `ai/`
  tree has **zero diff** in this checkpoint, as does the root
  `rrg` package (`src/`, root manifests — zero diff).
- **Product-name prose** — the backronym headings (`gev —
  Glance, Edit, View`), "`gev` is the companion terminal
  viewer…", the help page's title line, `docs/tui/AI.md` /
  `THEME.md` prose about the application, and generated-config
  template text (`# gev theme`, `# gev AI — …` in gev-ai).
  These name the product, not the executable; several live in
  gev-ai, which this checkpoint does not touch.
- **Protocol/wire strings** — `[gev fetched: …]` labels and
  the provider `X-Title: gev` header (gev-ai): conversation
  and wire behaviour, not binary identity.
- **Internal doc comments** — e.g. `app.rs`'s references to
  the create flow as `` `gev new <path>` ``: internal
  behaviour documentation, not user-facing text; the plan's
  enumerable touch-list scoped doc updates to main.rs/help.rs.
- **Test fixture names** — `gev-…` temp-dir prefixes and the
  like: internal, invisible, and several are load-bearing
  fixture identities.
- **Historical records** — `A6*`/`A7*` recovery docs,
  `DECISION.md`, `docs/tui/STEP-0-PLAN.md`: history is not
  rewritten.

## Stale-binary hygiene (Jojo's requirement)

Before rebuilding, every stale editor executable named `gev`
in this tree's target directories was removed — six
executables plus their five `.d` dep files:

- `tui/target/debug/gev` (209,923,752 B, Dec 8 03:01) and its
  hardlink `tui/target/debug/build/gev/5df74753a8803f4a/out/gev`
- `tui/target/debug/build/gev/1eac3b01ca0d3ec2/out/gev`
  (208,142,616 B, Dec 7 16:00)
- `tui/target/release/gev` (53,647,928 B, Dec 8 03:03) and its
  hardlink `tui/target/release/build/gev/d8b825b6bfde97a0/out/gev`
- `tui/target/release/build/gev/1912f9482ee7d051/out/gev`
  (53,507,552 B, Dec 7 16:03)
- the accompanying `gev.d` files (top-level release + the
  four `build/…/out/` copies)

Insulation, verified after **all** builds (debug test builds
and the release build): a tree-wide `find` for files named
`gev` or `gev.d` returns **nothing** — the builds produce
`gev-editor` only (`tui/target/debug/gev-editor`,
`tui/target/release/gev-editor`); `state_cli` resolves the
binary through `CARGO_BIN_EXE_gev-editor`, which Cargo only
defines for the renamed target; the PTY harness BIN points at
the renamed release binary (below). The `rrg` binaries and
gev-ai's artifacts were not touched — they are not stale, and
`libgev.rlib`/`libgev.d` remain, correctly: the lib name did
not change.

## Identity pins — results by name

All pass, assertions unchanged:

- `state_cli::dump_ignores_and_preserves_an_existing_state_file`
  and `state_cli::dump_creates_no_state_file` (2/2) — the
  renamed binary, spawned via `CARGO_BIN_EXE_gev-editor`,
  reads/preserves `~/.config/gev/state.toml` exactly as the
  old binary did; its `.config/gev` assertions are byte-for-
  byte the ones pinned before the rename.
- `theme::tests::state_path_resolves_beside_the_theme_file`
  and `theme::tests::config_file_path_resolves_ai_toml_beside_theme_and_state`
  — `/home/jo/.config/gev/state.toml`,
  `C:\Users\ncode\.config\gev\ai.toml` pins unchanged (inside
  the gev lib suite, 516/516).
- The gevcard/keyring identity surface (service `"gevcard"`,
  credential ids, file-backend paths) lives in gev-ai, whose
  tree is untouched and whose suite is green (277 lib + 21
  integration); the A7 state suites (gev `state`/`aistate`
  tests, gev-ai `statefile` tests) pass at conserved counts.
- Renamed-binary smoke: `gev-editor --help` prints the new
  usage; a usage error exits 2 with `try gev-editor --help`;
  the PTY runs (below) drive the renamed binary interactively
  against temp homes and assert `state.toml` contents under
  `.config/gev` — the same path the old binary wrote.

## Counts (Linux, decomposed) — conserved exactly

- root `rrg`: **259** (lib 195, bin 0, cli 46, extraction 9,
  extraction-support 3, property 4, snapshots 2, doc 0) —
  package untouched.
- `gev`: **541** (lib 516, bin 7, integration 18 = ai_a7a 5,
  golden 2, highlight 9, state_cli 2).
- `gev-ai`: **298** (lib 277, integration 21 = ai_client 6,
  ai_host_proof 5, ai_real_provider 2, ai_session 5,
  ai_stored 3) — package untouched.
- **Grand total 1098 = baseline 1098.** Expected Windows:
  **1095** (root 259, gev 541, gev-ai 295 — the established
  −3 platform delta in gev-ai's lib, 274).
- Goldens untouched (no golden file in the diff).
- `cargo check --all-targets` clean in gev and gev-ai;
  warning sets compared by the A7 method (forced re-check,
  sorted warning lines) — **identical** to the `fe5fafe`
  baseline in both packages.

## PTY smoke

The canonical harness `~/workspace/rrg-tui-screenshots/pty_ai_smoke.py`
was updated as an out-of-repo adjustment: its `BIN` now reads
`~/workspace/rrg-w5-verify/tui/target/release/gev-editor`
(it previously pointed at the old `rrg-tui` checkout's `gev`).
Run from `~/workspace/a8a0-smoke/` (log: `run.log` there)
against the final release binary: **67/67 checks passed**.
Release binary measured: 53,648,520 B (the `fe5fafe` `gev`
release was 53,647,928 B; +592 B, reported as measured).

## Forward notes recorded as binding (Jojo, 2026-12-08)

- **A8a.1** must NOT introduce an `rrg` dependency solely to
  share the recognised file-extension list used for path-like
  input detection.
- **A8c** must account for the separate Cargo target
  directories when testing sibling-first companion discovery.
- **A8f** must NOT treat modification time and file length
  alone as a guarantee of identical document snapshots.
- The **crossterm dependency decision remains deferred until
  A8b** (plan R6/B3).

## Stop

A8a.0 stops here for Jojo's review + Windows verification
(expected Windows grand total 1095; the three packages are run
independently, gev-ai standalone inside `ai/` included).
A8a.1 does not begin until accepted.
