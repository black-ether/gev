# refactor — cli/src/main.rs module split

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-16 22:08 +0800 CST
Completed: (pending)

## Original prompt

# Structural cleanup — CLI main.rs

Target: `cli/src/main.rs` (~9,534 lines).

Follow AGENTS.md and work against the current HEAD.

## Objective

Mechanically decompose main.rs into responsibility-based modules. Improve source locality while preserving CLI behavior.

## Proposed boundaries

Keep main.rs as the entry point, top-level argument parser and invocation router.

Extract the following modules under cli/src/:

- shell.rs — shell detection, dialect resolution and shell-specific system prompts (470–896).
- clipboard.rs — platform clipboard and OSC 52 support (1042–1233).
- command.rs — command-generation parsing, execution and output cleaning (898–1040, 1235–1532).
- document.rs — path detection, RRG location, document snapshots and outline acquisition (1655–1735, 3580–4207).
- model_cmd.rs — provider/model management commands (1737–2915).
- model_picker.rs — interactive provider/model picker (2917–3578).
- prompt.rs — terminal prompt abstraction and masked credential input (4270–4556).
- setup.rs — credential setup, first-run flow and model selection (4558–5055).
- prepare.rs — configuration resolution, preparation and freshness verification (4209–4268, 5057–5493).
- ask.rs — ask execution, turn construction and logging (5495–5764).
- tests.rs — move the existing inline test module into a separate file (5766–9534).

These boundaries are indicative. Inspect actual dependencies first. Adjust module boundaries and names where appropriate, then proceed directly unless a substantial architectural conflict exists.

## Constraints

- Mechanical extraction, not an architectural redesign.
- Preserve behavior, existing comments, test bodies and assertions.
- Preserve platform-specific cfg attributes and Windows/Linux/macOS implementations.
- Preserve CLI argument grammar, help output, exit codes, daemon behavior and logging.
- Keep visibility as narrow as practical.
- No new abstractions or dependencies.
- Do not reorganize existing standalone CLI modules.
- Do not further subdivide the extracted tests.rs in this task.
- Do not fix incidental defects or perform unrelated formatting.

## Verification

Reuse an applicable recent baseline, or establish one before extraction.

Use cargo check as necessary while moving code.

Compare the existing test inventory and run the complete CLI test suite once after extraction.

Perform one release build.

No new tests unless a specific extraction risk is not covered by existing tests. No new verification framework.

Commit coherent extraction units and report the resulting module structure, line counts, meaningful deviations and verification results.

Stop after completing this file. Do not push or merge.

## Requirements

- [ ] main.rs reduced to entry point, argument parsing, invocation routing
- [ ] ten production modules extracted under cli/src/, boundaries checked against real dependencies
- [ ] tests module moved to cli/src/tests.rs, not subdivided
- [ ] bodies/comments/cfg attributes preserved (pure move)
- [ ] visibility widened only to `pub(super)` where a caller requires it
- [ ] no new abstractions or dependencies; standalone CLI modules not reorganized
- [ ] cargo check clean while moving; clippy `-D warnings` clean
- [ ] test inventory unchanged (165 unit names) and full CLI suite green
- [ ] one release build

## Plan

1. Baseline: `cargo test` in cli/ (165 unit tests, 101 integration tests, 2 ignored) and the unit-name inventory at HEAD 3bd4e60.
2. Stage 1: leaf modules `prompt.rs`, `shell.rs`, `clipboard.rs`.
3. Stage 2: `document.rs`, `model_cmd.rs`, `model_picker.rs`, `setup.rs`, `prepare.rs`, `ask.rs`, `command.rs`.
4. Stage 3: the inline test module to `tests.rs`.
5. Report module structure, line counts, deviations, verification.

## Progress

### Stage 1 — prompt.rs, shell.rs, clipboard.rs

Moved 854 non-blank lines verbatim (34 runs, all byte-identical). Baseline and
stage-1 `cargo test` in cli/: 163 unit passed + 2 ignored, 101 integration
passed — identical to the baseline run. `cargo check --all-targets` clean.

Main.rs keeps the crate doc, the `mod` declarations, the crate-root re-exports
that keep the standalone modules' `crate::` paths valid
(`pub(crate) use prompt::{Prompt, TerminalPrompt};` for profile_cmd.rs), the
production imports, the `#[cfg(test)] use <module>::*;` globs the inline test
module needs, and the router items.

### Stage 2 — document, model_cmd, model_picker, setup, prepare, ask, command

Moved 5,025 non-blank lines verbatim (138 runs, all byte-identical after the
`pub(super)` prefixes). Full CLI suite identical to baseline: 163 unit passed +
2 ignored, 101 integration passed. Unit-name inventory diff empty.
`cargo check --all-targets` clean (the only warnings are the two pre-existing
`unused_mut` ones in update/tests.rs and the integration tests).

Widening: items/methods the remaining main.rs, a sibling module or the test
module names are `pub(super)`; struct fields read across a module boundary are
`pub(super)`; declarations named by a widened signature are `pub(super)` so
`private_interfaces` stays quiet. Crate-root re-exports keep the standalone
modules (`daemon.rs`, `profile_cmd.rs`, `session_driver.rs`) on their existing
`crate::X` paths, so none of them was edited.

Line counts after stage 2: main.rs 4,426 (router + inline tests);
ask 285, clipboard 200, command 479, document 715, model_cmd 1,158,
model_picker 706, prepare 496, prompt 291, setup 506, shell 406.

### Stage 3 — the inline test module to tests.rs

The 3,666-line inline `#[cfg(test)] mod tests` became `cli/src/tests.rs`,
dedented by exactly four spaces; the raw-string fixture lines that start at
column 0 stayed untouched, so every body line is the source line or the source
line dedented by four (3,763 lines compared, all matching). `use super::*;`
stays the file's first line; the module glob imports and the std/gev-ai imports
the shared list used to provide follow it.

main.rs is now 608 lines: crate doc, `mod` list, crate-root re-exports, the
router (`main`, `run_invocation`, the ask/command grammar, `ai_route`), and
`#[cfg(test)] mod tests;`.

One correction carried in this commit: two section banners had absorbed the doc
comment of the item after them across a module boundary (`ProviderRow`'s note
had landed in model_picker.rs; the same for the detached `refusal_text` note in
prepare.rs). Their banner ranges now end at the comment block, so each note sits
with its item.

## Report

Outcome: (pending)
