# refactor: decompose ai_panel.rs into responsibility submodules

- Agent: Coder S (Hermes, profile coder-s)
- Started: 2026-12-16 19:02 +0800
- Completed: 2026-12-16 19:49 +0800

## Prompt (verbatim)
# Structural cleanup — ai_panel.rs

Target: `tui/src/app/ai_panel.rs` (approximately 9,966 lines).

Follow AGENTS.md. Work against the current HEAD.

## Objective

Improve source locality by mechanically decomposing this file into responsibility-based submodules. Preserve existing behavior.

## Proposed structure

Keep `ai_panel.rs` as the parent module containing AiPanel state and central coordination.

Extract natural function and type groups into `ai_panel/`:

- config.rs — profile/provider resolution, state reconciliation, send-time freshness.
- context.rs — document targets, selections, context assembly and HostDocument adapter.
- conversation.rs — conversation lifecycle, logging, send, cancellation and streaming outcomes.
- proposal.rs — edit proposal extraction, validation and application.
- selectors.rs — provider/model dropdowns and model discovery.
- providers.rs — provider forms, credentials, connection testing and provider management.
- commands.rs — slash-command handling and suggestion rendering.
- settings.rs — settings state, mutation, input handling and rendering.
- render.rs — shared panel, transcript, input and scrollbar rendering.

Feature-specific rendering may move alongside its feature rather than into the general rendering module.

## Assessment and execution

First inspect actual function dependencies and module visibility requirements.

The proposed boundaries come from the source outline, not a complete dependency analysis.

If they are broadly compatible with the implementation, proceed directly. Minor adjustments to module names and boundaries are at your discretion.

Stop and report only if a substantial dependency problem would require architectural changes.

Use multiple impl Model blocks where appropriate. Preserve existing caller interfaces and use narrowly scoped Rust visibility or re-exports where required.

## Constraints

- Move existing code rather than rewrite it.
- No behavior changes.
- No new abstractions, dependencies or state-management architecture.
- Preserve existing comments and tests.
- Do not split the main tests.rs file or clean up other production modules in this task.
- Do not fix incidental bugs discovered during extraction.

## Verification

Use cargo check during extraction as necessary.

Run the complete editor test suite once after the decomposition and perform a release build.

Do not add new tests unless the extraction introduces a specific risk that existing tests cannot cover.

Commit coherent extraction units. Report the resulting module structure, approximate line counts, any deviations from the proposed boundaries and verification results.

Stop after completing this file. Do not push or merge.
# Structural cleanup — ai_panel.rs

Target: `tui/src/app/ai_panel.rs` (approximately 9,966 lines).

Follow AGENTS.md. Work against the current HEAD.

## Objective

Improve source locality by mechanically decomposing this file into responsibility-based submodules. Preserve existing behavior.

## Proposed structure

Keep `ai_panel.rs` as the parent module containing AiPanel state and central coordination.

Extract natural function and type groups into `ai_panel/`:

- config.rs — profile/provider resolution, state reconciliation, send-time freshness.
- context.rs — document targets, selections, context assembly and HostDocument adapter.
- conversation.rs — conversation lifecycle, logging, send, cancellation and streaming outcomes.
- proposal.rs — edit proposal extraction, validation and application.
- selectors.rs — provider/model dropdowns and model discovery.
- providers.rs — provider forms, credentials, connection testing and provider management.
- commands.rs — slash-command handling and suggestion rendering.
- settings.rs — settings state, mutation, input handling and rendering.
- render.rs — shared panel, transcript, input and scrollbar rendering.

Feature-specific rendering may move alongside its feature rather than into the general rendering module.

## Assessment and execution

First inspect actual function dependencies and module visibility requirements.

The proposed boundaries come from the source outline, not a complete dependency analysis.

If they are broadly compatible with the implementation, proceed directly. Minor adjustments to module names and boundaries are at your discretion.

Stop and report only if a substantial dependency problem would require architectural changes.

Use multiple impl Model blocks where appropriate. Preserve existing caller interfaces and use narrowly scoped Rust visibility or re-exports where required.

## Constraints

- Move existing code rather than rewrite it.
- No behavior changes.
- No new abstractions, dependencies or state-management architecture.
- Preserve existing comments and tests.
- Do not split the main tests.rs file or clean up other production modules in this task.
- Do not fix incidental bugs discovered during extraction.

## Verification

Use cargo check during extraction as necessary.

Run the complete editor test suite once after the decomposition and perform a release build.

Do not add new tests unless the extraction introduces a specific risk that existing tests cannot cover.

Commit coherent extraction units. Report the resulting module structure, approximate line counts, any deviations from the proposed boundaries and verification results.

Stop after completing this file. Do not push or merge.

## Requirements

- [x] Parent keeps AiPanel state + central coordination
- [x] Responsibility groups extracted to `tui/src/app/ai_panel/*.rs`
- [x] Caller interfaces preserved (pub(super) / pub(in crate::app) / re-exports only)
- [x] Pure moves: no behaviour, comment or test changes
- [x] tests.rs untouched
- [x] `cargo test` for the editor crate green after the decomposition
- [x] Release build succeeds
- [x] Coherent per-module commits
- [x] Report module structure, line counts, deviations, verification

## Report

- Outcome: done.

- What changed:
  `tui/src/app/ai_panel.rs` 9,966 -> 955 lines; the feature code now lives in
  nine child modules under `tui/src/app/ai_panel/`:

  | file | lines | contents |
  |---|---|---|
  | ai_panel.rs | 955 | `AiPanel` state, `AiEntry`, `short_session_id`, open path, key dispatch, chat input |
  | config.rs | 1,171 | profile/provider resolution, open-time state reconcile, send-time freshness gate, `PendingSelect` |
  | context.rs | 928 | ask target and selection snapshot, the three context policies, preview/pending wording, `PanelDocument` + `HostDocument` |
  | conversation.rs | 521 | send, cancel, research log, event drain, transcript effects of outcomes |
  | proposal.rs | 672 | `AiProposal`, fenced-block extraction, think-tag strip, edit-home validation, draft landing |
  | selectors.rs | 1,448 | switcher dropdown, model discovery/cache, manual model entry, dropdown rendering |
  | providers.rs | 2,597 | provider add/edit form, stored-key forms, removal, connection test, disclosure gate, form rendering |
  | settings.rs | 907 | `SettingId`/`SETTING_ROWS`/`SettingsState`, row values, mutation cycle, key handling, rendering |
  | slash.rs | 340 | command-shape detection, suggestions, execution, suggestion rendering |
  | draw.rs | 551 | title/transcript/input framing, scrollbar, `render_ai_panel`, draw-time text helpers |

  Tree total 10,090 lines (+124: module docs, sibling imports, `impl Model {`
  wrappers, `mod` declarations).

- How:
  A line-span exporter cut each item (with its doc comments) and each
  `impl Model` method out of the parent and pasted it into a child, in nine
  dependency-ordered stages (proposal, slash, settings, config, providers,
  selectors, context, conversation, draw), each its own commit. A verifier
  re-derived the spans from the pre-stage blob and checked, per stage, that the
  parent body equals the original minus exactly those lines and that the child
  body equals the moved lines token for token, allowing only the visibility
  prefixes, the two `super::` -> `crate::app::` rewrites and the field
  widenings listed below. A final inventory check confirms all 41 original
  items (32 + 9 new `mod` declarations) and all 141 `impl Model` methods exist
  exactly once across the ten files.

- Verification:
  - `cargo check --manifest-path tui/Cargo.toml --all-targets`: clean; the only
    warnings are the two pre-existing ones in `tests.rs` (`unused variable home`,
    `unused mut`).
  - `cargo test --manifest-path tui/Cargo.toml` on the final tree: 742 lib +
    7 + 5 + 2 + 9 + 2 + 0 integration tests, all pass, exit 0 (baseline before
    the change was also green with 742 lib tests).
  - `cargo build --release --manifest-path tui/Cargo.toml`: succeeds;
    `target/release/gev-editor`, 48,939,520 bytes.
  - `git status` clean after the last commit; `tui/src/app/tests.rs` untouched.

- Deviations and decisions:
  - `render.rs` -> `draw.rs` and `commands.rs` -> `slash.rs`: the parent already
    imports `super::render` (the app's render module) and `crate::commands`, so a
    child with either name would have shadowed a name the moved code uses.
  - `PendingSelect` lives in `config.rs` (next to `poll_pending_select`), not in
    `selectors.rs`; the dropdown only constructs it.
  - The form-opening methods (`ai_open_add_form`, `ai_add_preset`,
    `ai_open_edit_form`) moved to `providers.rs` with the form they build, so
    `ProviderForm`'s fields stay private to that module.
  - Feature-specific rendering stayed with its feature (`render_ai_form`,
    `render_credential_form` in providers; `render_model_entry`,
    `ai_dropdown_lines*` in selectors; `ai_settings_lines` in settings;
    `ai_command_lines` in slash); `draw.rs` holds only the shared frame,
    transcript, input and scrollbar drawing. `ai_panel_width` went with its only
    caller, the dropdown renderer.
  - Visibility: types named outside `ai_panel` (tests, mouse, render) are
    `pub(in crate::app)` and re-exported from the parent with `pub(super) use`,
    the test-only ones under `#[cfg(test)]`; methods are `pub(super)` unless a
    module outside `ai_panel` calls them (`pub(in crate::app)`), with
    `poll_ai_events` keeping its `pub`. Fields declared `pub(super)` in the old
    file became `pub(in crate::app)` (same effective visibility); a handful of
    private fields read across the new modules were widened to `pub(super)`
    (`PendingSelect::name/attempts`, the four `ProviderPreset` fields,
    `PanelDocument::lines/sections`). No `pub(crate)`/`pub` widening beyond
    that.
  - The parent's module header now names the child modules; no other comment
    changed.

- Left over:
  - `cargo fmt --check` is not clean repo-wide before or after this change
    (`tui/src/ai.rs` and others differ); the move did not reformat anything, and
    ~3 signatures gained a long line from the visibility prefix, in keeping with
    the file's existing style. Running the formatter is a separate decision.
  - No behaviour change was observed or intended; no bug found during the
    extraction was fixed.

