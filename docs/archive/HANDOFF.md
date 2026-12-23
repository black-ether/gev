# HANDOFF — development handoff to Codex (2026-12-09)

> Historical snapshot. Consult [MAP.md](../../MAP.md) and
> [ENGINEERING.md](../ENGINEERING.md) for current architecture and contracts.

This document hands the rrg/gev project over for local development
on Jojo's Windows machine. It states what the product is today, the
accepted baseline, what is stable, what is known to be unfinished,
and where the next phase (A8j) is expected to go. Standing rules for
any agent live in the repo-root `AGENTS.md`; the current
architecture is `docs/ARCHITECTURE.md`; the invariants that must not
be reversed are `docs/ENGINEERING.md`. Historical checkpoint
records are in `docs/archive/`.

## What gev is today

A standalone AI terminal utility in three executables, built from
four standalone Cargo packages (no workspace):

- **`gev`** (`cli/`, package `gev-cli`) — the lightweight primary
  executable. Ask an AI provider a question from the command line
  (`gev "question"`), with piped text or `--file` as document
  context and structural retrieval via the `rrg` binary when one is
  available; generate (never execute) a shell command
  (`gev -c "instruction"`); manage providers and models
  (`gev model`); open files in the editor (`gev open` / `gev new`,
  delegated). Stateless per invocation, stdout carries the final
  answer only, logging off unless `--log` is given. Links only
  `gev-ai`.
- **`gev-editor`** (`tui/`, package `gev`) — the terminal outline
  viewer/editor for rrg outlines: folded structure view, section
  editor with hash-guarded saves and real undo (Ctrl+Z, crossing
  saves), comments view, find, themes, and the AI panel — including
  selection-based AI editing (ask for a rewrite on a selection; a
  clean single-block reply lands as an unsaved draft in the edit
  buffer; Ctrl+S commits, Esc discards, Ctrl+Z reverses).
- **`rrg`** (root package) — the structural outline engine: folded,
  numbered outlines over 24 tree-sitter language ids, TOML-profile
  languages, and a generic fallback; `outline` / `line` / `find`
  plus `--json`. Unchanged in role since the project's start; also
  serves as gev's structural-retrieval subprocess.
- **`gev-ai`** (`ai/`, package `gev-ai`) — the shared AI engine
  (provider resolution, credential storage, sessions, the NEED
  fetch loop, context building). A strictly internal library.

Distribution today is two fixed shapes: **Lite** = `gev` alone;
**Full** = `gev` + `gev-editor` + `rrg`. A8j is expected to replace
this with a single lightweight core plus independently installable
executable extensions (see "Next direction" below).

## How it got here (briefly)

rrg began as a code-outline tool for coding agents. The viewer
(gev-editor) grew an AI panel (explain/ask with a plain-text NEED
fetch loop that works on models without tool use). The A6
programme hardened provider and credential handling (origin-bound
stored credentials, distinct failure classes, no silent provider
substitution). A7 extracted the AI engine into gev-ai with one
shared `state.toml`. A8 built the standalone `gev` CLI on gev-ai
alone — routing, first-run setup, a send-time freshness gate,
`gev model`, pipes and snapshot-based document context, `gev -c`
command generation — then A8i added selection-based AI editing to
the editor, preceded by a real undo implementation. Each stage was
checkpointed, pushed, and gated on Jojo's Windows manual
verification; the records are in `docs/archive/checkpoints/`.

## Accepted baseline

- **Branch / tip:** `windows-w5-verify` @ `154a6a4` (the A8i.1
  auto-land record commit). This handoff's documentation commits
  sit on top of it; no production code changed after `154a6a4`
  (comment-only reference repairs excepted — see the cleanup
  commit messages).
- **Tests (Linux, measured on the handoff VM at `154a6a4`, release
  profile): 1323 passing, 0 failing**, decomposed: rrg 259,
  gev-ai 307, gev-cli 145, gev-editor 612. **Expected Windows
  total: 1317** (six tests are platform-gated; the delta is
  expected, not a failure). CI (`.github/workflows/test.yml`,
  windows-latest + ubuntu-latest, per-package `cargo test --all`
  plus the dependency-closure boundary steps) was green on the
  `154a6a4` push.
- **Binary footprints (Linux release, measured at handoff):**
  gev 9,421,816 B · gev-editor 53,702,128 B · rrg 44,583,168 B.
  (The A8I1 record's figures differ by under 1.1 KB — rebuild
  variance on this VM; Windows `.exe` sizes are Jojo's to measure.)
  Dependency closures, excluding each package itself: gev-cli 177,
  gev-editor 315, gev-ai 158, rrg 81.
- **Verified vs expected.** Verified on Windows by Jojo during
  development: the A8f pipe/document flows, the A8g integration
  baseline, the clipboard copy in PowerShell, parent-process shell
  detection in Git Bash, and the A8i flow end-to-end (his live
  retests produced the offer-relaxation and auto-land follow-ups).
  Still **expected, not yet confirmed** at handoff: the Git Bash
  clipboard retest against the Win32-API build (the OSC 52 build
  failed there; the API build is staged and CI-green but the
  retest had not been reported), the remaining shell-detection
  matrix rows (pwsh→Git Bash, Git Bash→pwsh, standalone pwsh 7 /
  PowerShell 5.1 / CMD), and the consolidated manual checklist in
  `~/workspace/rrg-a8h-verification-checklist.md` (outside the
  repo). Treat CI-green as the floor, not as Windows proof.

## Known technical debt and unresolved limitations

- **A8i.1b is approved but NOT implemented**: blank-file generation
  (`gev new` on a not-yet-existing file; the whole empty buffer as
  the edit target). The plan is `~/workspace/rrg-a8i-plan.md`
  (Amendment 2); the selection flow it extends is in the editor
  today.
- **A8i scope fences (deliberate, not bugs):** one contiguous range
  inside one section per edit; multi-site edits are out of scope
  (the model may only flag out-of-range consequences); comments
  view refuses AI-edit landings; selection for editing is
  mouse-driven in the view (no keyboard-only selection path yet).
- **Stale `rrg get` references**: `src/lib.rs`'s header and one
  usage string in `src/cli.rs` still mention a `get` subcommand
  that does not exist (the enum has only `line` and `find`).
  Cosmetic; left untouched by the handoff to keep production
  output byte-identical.
- **Pre-existing warning**: one `unused_mut` warning in gev-ai's
  `manage.rs`, unrelated to any recent work.
- **Transient test flake**: a process-spawn test in this sandbox
  has failed three times across the programme (different tests,
  never reproduced on re-run, never seen on CI's Windows/Ubuntu
  runners). Recorded in the checkpoint records; no code change was
  ever made in response.
- **macOS**: parent-process shell detection for `gev -c` is
  deliberately not implemented (env detection only) — no
  unverified native code was shipped.
- **OSC 52 platforms**: on Linux/macOS the `-c` "copied" note
  means the sequence was emitted, not confirmed; only the Windows
  clipboard-API path confirms. Documented in
  `docs/ENGINEERING.md`.
- **Crates.io publication is on hold** (Jojo's standing
  decision); the orphan-report patch
  (`~/workspace/rrg-a6g-orphan-report-fix.patch`, outside the repo)
  is prepared and verified but deliberately unapplied — Jojo's
  call, do not apply it unprompted.
- The disappearing-OpenRouter report was investigated, not
  reproduced, and **waived by Jojo** — closed; reopen only if he
  raises it again.

## Stable — do not disturb without a specific brief

- The rrg extraction core and its tiers/profiles (years of
  measured behaviour; goldens pin the output).
- gev-ai's credential and state machinery: origin binding,
  failure classes, per-op commit-fold adoption,
  reload-and-reconcile, the two-owner `state.toml` transactions.
- The A8d freshness gate and the no-silent-substitution rule.
- The settled CLI grammar (`gev "question"`, `gev model`,
  `gev -c`, delegation verbs, exit codes, stdout/stderr split).
- The A8f snapshot contract (same bytes by construction).

## Likely to change in A8j

Per Jojo's direction: the distribution model. Expect work around
how companion executables are discovered, installed, versioned and
updated — the current sibling-first/PATH discovery and the fixed
Lite/Full shapes are the surface most likely to be revisited.
`gev update` and a missing-companion download offer were deferred
from A9 planning into this space. Do not treat anything in this
section as a spec; A8j gets its own plan.

## Next direction: core + extensions (context, not a design)

Jojo's stated direction is a **single lightweight core with
independently installable executable extensions**, replacing the
fixed Lite/Full model. How the current architecture already leans
that way:

- `gev` links only `gev-ai`; everything heavy is already a
  separate executable reached at runtime, not link time.
- Companions are discovered dynamically (sibling of the running
  executable first, then PATH) and invoked by argv with exact
  exit-code propagation — an extension model needs discovery and
  invocation semantics much like these.
- Structural retrieval is a subprocess contract over a snapshot
  file with a content-hash identity (A8f), so an extension can
  serve the core without sharing a build.
- Host responsibilities are already separated from the engine:
  gev-ai knows nothing of terminals; hosts own prompts, logging
  and presentation (e.g. `Session::set_system_prompt`).

Obstacles to expect (identify, not solve, here):

- Discovery today recognises two companions **by name**
  (`gev-editor`, `rrg`); a general extension registry/manifest
  does not exist.
- gev and its companions currently assume **same-build
  versions**; delegation does not negotiate or check companion
  versions. Independently installed extensions break that
  assumption.
- The editor and CLI share identity through one config directory
  and one `state.toml`; independently versioned components
  sharing mutable state need a compatibility story.
- There is no install/update lifecycle at all (no `gev update`,
  no download offer) — deliberately deferred, not forgotten.

Reusable mechanisms for whatever A8j designs: sibling-first
discovery + argv delegation (`cli/`'s delegate path), the A8f
snapshot contract, the `Prompt` seam in the CLI, gev-ai's
`Session` host-substitution pattern, the freshness gate, and the
shared `capability_annotation` formatter.

## Source entry points and tests

- CLI routing and all `gev` behaviour: `cli/src/main.rs`;
  integration suites in `cli/tests/` (`cli_ask.rs`, `cli_pipes.rs`,
  `cli_command.rs`, `cli_delegate.rs`, `cli_model.rs`,
  `cli_setup.rs`).
- AI engine: `ai/src/` — resolution and state in `manage.rs` /
  `aistate` modules, transport and NEED loop in `client.rs`;
  host-proof suite `ai/tests/ai_host_proof.rs`.
- Editor: `tui/src/` — AI panel and A8i in
  `tui/src/app/ai_panel.rs`, edit sessions and undo in
  `tui/src/app/edit_session.rs` and `tui/src/edit.rs`; the large
  in-process suite `tui/src/app/tests.rs` drives real key/mouse
  dispatch; goldens under `tui/tests/`.
- rrg engine: `src/` (tiers in `tier1.rs` / `tier2.rs` /
  `tier3.rs`, extraction modules in `src/extract/`); CLI
  integration in `tests/cli.rs`; fixtures in `fixtures/` (do not
  move — tests address them by path).
- PTY smoke harness (editor, 67 scenarios, baseline 67/67):
  `~/workspace/rrg-tui-screenshots/pty_ai_smoke.py` — **outside
  the repo**; its binary path points at the shared
  `target/release/gev-editor`.

## Local build and verification

```sh
git pull            # then rebuild — stale binaries have caused
                    # multiple false bug reports
cargo build --release            # in each package dir; all
                                 # binaries land in target/release/
cargo test --all                 # per package: ., ai/, cli/, tui/
```

- There is no workspace; build/test each package from its own
  directory. The shared target dir comes from
  `.cargo/config.toml`.
- Windows checks: use `--tests` / `--all-targets`; HTTP fixtures
  are blocking-socket by rule (see `docs/ENGINEERING.md`).
- CI runs the same per-package suites on windows-latest and
  ubuntu-latest plus the dependency-closure boundary steps; a
  red CI blocks acceptance of any checkpoint.
- Manual verification ritual: pull, rebuild, then run the
  scenario; the consolidated checklist lives outside the repo at
  `~/workspace/rrg-a8h-verification-checklist.md`.

## Documents outside the repo (reference locations)

Planning and decision material that was never committed to the
repo lives in `~/workspace/` on the handoff VM, notably:
`rrg-a6-plan.md`, `rrg-a7-plan.md`, `rrg-a8-plan.md` (Revision 2
governs the A8 design, with dated amendments), `rrg-a8i-plan.md`
(the A8i plan as amended, incl. the modeless amendment and the
A8i.1b slice definition), `rrg-a7f-fold-decision.md`,
`rrg-ai-design.md`, `A8H-REFERENCE-FROM-HANA.md` (external design
reference), and `rrg-a8h-verification-checklist.md`. These are
historical/planning records; the repo's active docs supersede
them where they differ.
