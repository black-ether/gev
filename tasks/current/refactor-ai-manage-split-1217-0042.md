# refactor — ai/src/manage.rs module split

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-17 00:42 +0800 CST
Completed: (pending)

## Report

(pending)

## Original prompt

# Structural cleanup — ai/src/manage.rs

Target: `ai/src/manage.rs` (~6,480 lines).

Follow AGENTS.md and work against the current HEAD.

## Objective

Mechanically decompose provider management into responsibility-based submodules while preserving behavior and existing public APIs.

## Proposed structure

Keep manage.rs as the parent module containing shared management locks, deadlines, common types, validation, shared helpers and public re-exports.

Extract into `ai/src/manage/`:

- selection.rs — selector migration, clearing, activation, provider selection and block lifting (504–1010, 1467–1499).
- credentials.rs — credential ID generation, credential setup and deletion (1012–1228).
- add.rs — provider addition and activation (1230–1465, 1501–1653).
- edit.rs — provider editing, renaming, state and file transactions (1655–2771).
- remove.rs — provider removal, cleanup and credential aftermath (2773–3823).
- tests.rs — existing inline test module (3825–6480).

Inspect actual dependencies first. These ranges are indicative. Adjust boundaries where appropriate and proceed directly unless a substantial architectural conflict exists.

## Constraints

- Mechanical extraction only.
- Preserve existing `gev_ai::manage::*` import paths.
- Preserve management lock ownership, acquisition order, transaction boundaries, deadlines and failure semantics.
- Preserve credential security and provider selection behavior.
- Preserve existing comments, tests and assertions.
- Use narrowly scoped visibility and re-exports.
- No new abstractions, dependencies or behavior changes.
- Do not consolidate with client/provider_write.rs, profile.rs or persistence modules.
- Do not further subdivide the extracted tests.rs.
- No incidental fixes or unrelated warning cleanup.

## Verification

Reuse the recent passing baseline.

Compare the test inventory and run the AI crate test suite once after extraction. Check that CLI and editor still compile.

No new tests, repeated full-suite runs, release builds or separate verification framework.

Commit coherent extraction units and report the resulting module structure, line counts, deviations and verification results.

Stop after completing this file. Do not push or merge.

## Plan log

- Baseline at HEAD a95ac4b: `ai` lib tests 327, `manage::tests::*` 64; full
  `cargo test --all` green (327 lib + 38 integration).
- Item graph inspected: the parent's shared helpers feed every operation;
  selection is the only module the others import from (`activate`,
  `lift_block_for`, `clear_block_in_state`, `migrate_selector`,
  `rename_selection_in_state`, `clear_selector`, `SelectorClear`,
  `blocked_reason`), add→edit for `StateRefusal`, and `blocked_reason` takes
  remove's public `EffectiveAftermath` — one back-edge, no cycle problem.
- Commit unit 1: the inline test module moves to `manage/tests.rs` (production
  still inline). Commit unit 2: the five production modules extract.

## Requirements checklist

- [ ] Inspect the item/dependency graph before extraction; adjust boundaries if needed.
- [ ] manage.rs keeps locks, deadlines, common types, validation, shared helpers and re-exports.
- [ ] selection/credentials/add/edit/remove/tests extracted to `ai/src/manage/`.
- [ ] `gev_ai::manage::*` import paths preserved (public API re-exported).
- [ ] Lock ownership/order, transaction boundaries, deadlines, failure semantics unchanged.
- [ ] Comments, tests and assertions preserved (tests not subdivided).
- [ ] Narrow visibility only; no new abstractions, deps or behavior changes.
- [ ] Test inventory compared to baseline; AI suite run once after extraction.
- [ ] CLI and editor compile.
- [ ] Coherent extraction commits; structure, line counts, deviations, verification reported.
