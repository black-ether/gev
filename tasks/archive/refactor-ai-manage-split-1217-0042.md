# refactor — ai/src/manage.rs module split

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-17 00:42 +0800 CST
Completed: 2026-12-17 01:00 +0800 CST

## Report

Outcome: done.

What changed: `ai/src/manage.rs` (6,480 lines at HEAD a95ac4b) is now the module's
parent file — module doc, imports, `mod` list, re-exports, the shared management
lock/deadlines/common types/validation/helpers (515 lines). Five files under
`ai/src/manage/` carry the operations, plus the moved inline test module. No
other production file changed; no test was added, removed or edited.

    file                       lines   what it owns
    manage.rs                    515   module doc, mods + `pub use` re-exports,
                                        ManagementLock/acquire_management_lock,
                                        Home, ValidationFailure, ManageFailure,
                                        SelectionHalf, the two deadlines,
                                        provider_from_added/added_from_provider/
                                        normalized/validate_new/name_conflict/
                                        effective_list/combine_selection
    manage/selection.rs          553   SelectorMigration + migrate_selector,
                                        blocked_reason, SelectorClear +
                                        clear_selector, clear_block_in_state,
                                        rename_selection_in_state, activate,
                                        lift_block_for, SelectOutcome,
                                        select_provider
    manage/credentials.rs        224   credential_id_slug, generate_credential_id,
                                        CredentialDeleteOutcome, setup_credential,
                                        delete_stored_credential
    manage/add.rs                402   AddDefinition/AddOutcome/MgmtGate/
                                        MgmtAppend/StateRefusal/Activation,
                                        management_append, add_provider,
                                        add_provider_for_profile,
                                        add_provider_locked, add_to_state
    manage/edit.rs             1,133   ProviderEdit/EditDefinition/EditFacts/
                                        EditOutcome/EditValue/SelectorRide/
                                        FileEditValue/FileEditRefusal,
                                        target_home, apply_edit,
                                        edit_already_reflected, edit_provider,
                                        edit_provider_locked, renaming_applies,
                                        edit_in_state, edit_in_file
    manage/remove.rs           1,064   RemoveDefinition/EffectiveAftermath/
                                        CredentialFate/RemoveOutcome/RemoveValue/
                                        CleanupFacts/FileRemoveRefusal/
                                        FileRemoveStep, aftermath_core,
                                        removal_aftermath, credential_fate,
                                        remove_provider, remove_provider_locked,
                                        remove_from_state,
                                        removal_cleanup_in_state,
                                        file_remove_definition_tx,
                                        remove_from_file
    manage/tests.rs            2,655   the inline test module, dedented, not
                                        subdivided

How: every range was cut on an item boundary with its doc comments and used
verbatim; each new file opens with only the imports its own code references
(derived by scanning the sliced text with comments and string literals
stripped), and the parent keeps `pub use self::<module>::*;` for all five
production modules, so every `gev_ai::manage::X` path still resolves. Commit
units: c201841 moved the test module first (production still inline), this
commit extracts the five production modules.

Where it matters to the rules the module owns: the management lock is still
acquired first in each public operation, the deadline constants are the same
two values, no transaction was reordered or merged, and each public operation
still calls its `*_locked` body exactly once.

Verification:
- Move proof against `git show a95ac4b:ai/src/manage.rs`: each new file's body
  equals its HEAD slice byte-for-byte after reversing the listed substitution
  (`pub(super)` keywords) — parent 149–502, selection 504–1010 + 1467–1499,
  credentials 1012–1228, add 1230–1465 + 1501–1653, edit 1655–2771, remove
  2773–3823. No item was split; only `lift_block_for` changed position, into
  selection.rs as the prompt proposed.
- tests.rs equals the inline module body dedented by exactly four spaces plus
  the four-line preamble; the three `\`-continued string literals in
  `child_spec_for` and the closing braces keep their original indentation
  (dedent is string-literal aware). Module path stays `manage::tests::*`.
- Test inventory: `cargo test --lib -- --list` sorted, diffed against the
  pre-change baseline after stripping the `manage::tests::` prefix — empty.
  327 unit tests before and after, 64 of them `manage::tests::*`.
- AI crate suite, `cargo test --all` on the final tree: 327 lib tests and 38
  integration tests (11/5/2/16/3/1), 0 failed, 0 ignored.
- `cargo check --all-targets` in `ai/`: 0 errors, the same 4 pre-existing
  warnings as HEAD (ailog.rs ×2, profile.rs ×2), none in `manage/`.
- CLI `cargo check --all-targets`: exit 0, 0 errors. Editor `cargo check
  --all-targets`: exit 0, 0 errors. Both compile against the unchanged
  `manage::*` surface.
- `cargo doc --no-deps` in `ai/`: builds; 9 warnings, all the pre-existing
  "links to private item" class also present at HEAD; none mention `manage`.

Left over: none. Judgement calls, all mechanical:

1. One back-edge: `blocked_reason` (selection.rs) takes remove.rs's public
   `EffectiveAftermath`, so selection.rs has `use super::remove::…`. Rust
   allows it and the prompt places the block-wording helper in selection.rs;
   no item was moved to break it.
2. `lift_block_for` (HEAD 1467–1499) sits inside the add range but belongs to
   block lifting, so it moved to selection.rs as proposed; add.rs re-imports
   it. The remaining add items stay in their original order.
3. Visibility (narrowest that compiles, effective visibility unchanged — all
   of it is still invisible outside `manage`):
   - parent: `STRICT_DEADLINE`, `PREF_DEADLINE`, `validate_new`,
     `name_conflict`, `normalized`, `provider_from_added`,
     `added_from_provider`, `effective_list`, `combine_selection` → `pub(super)`;
   - selection: `SelectorMigration`, `SelectorClear`, `migrate_selector`,
     `blocked_reason`, `clear_selector`, `clear_block_in_state`,
     `rename_selection_in_state`, `activate`, `lift_block_for` and the
     `half`/`migrated` impl methods → `pub(super)`;
   - add: `StateRefusal` → `pub(super)`.
   Everything already `pub` stayed `pub`.
4. tests.rs preamble: the old parent `use` block used to supply `aistate`,
   `CredentialError` and `CredentialStore` through `use super::*`, so the test
   file now imports them itself (`use crate::aistate;`, and the two names
   added to its `crate::client` import). Two extra lines, no test body touched.
5. `manage.rs` keeps the module doc verbatim; the `mod` list and re-exports
   were inserted after the imports, before the shared items. Net file growth
   is +66 lines across the seven files (preambles, `mod`/re-export block, the
   test file's preamble and blank separators).
6. `cargo fmt --check` is not clean at HEAD (100 diffs in this one file, 428 in
   the crate) and is not enforced here; nothing was reformatted. The new
   preamble lines are formatted the way rustfmt would print them, and the
   import group order matches the file's existing convention (`client`,
   `persist`, `spanwrite`, `aistate`), which rustfmt would reorder — so each
   new file still shows a line-1 diff, exactly as HEAD's file did.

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

- [x] Inspect the item/dependency graph before extraction; adjust boundaries if needed.
- [x] manage.rs keeps locks, deadlines, common types, validation, shared helpers and re-exports.
- [x] selection/credentials/add/edit/remove/tests extracted to `ai/src/manage/`.
- [x] `gev_ai::manage::*` import paths preserved (public API re-exported).
- [x] Lock ownership/order, transaction boundaries, deadlines, failure semantics unchanged.
- [x] Comments, tests and assertions preserved (tests not subdivided).
- [x] Narrow visibility only; no new abstractions, deps or behavior changes.
- [x] Test inventory compared to baseline; AI suite run once after extraction.
- [x] CLI and editor compile.
- [x] Coherent extraction commits; structure, line counts, deviations, verification reported.
