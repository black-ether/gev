# refactor: decompose ai_panel.rs into responsibility submodules

- Agent: Coder S (Hermes, profile coder-s)
- Started: 2026-12-16 19:02 +0800
- Completed: (pending)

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

## Requirements

- [ ] Parent keeps AiPanel state + central coordination
- [ ] Responsibility groups extracted to `tui/src/app/ai_panel/*.rs`
- [ ] Caller interfaces preserved (pub(super) / pub(in crate::app) / re-exports only)
- [ ] Pure moves: no behaviour, comment or test changes
- [ ] tests.rs untouched
- [ ] `cargo test` for the editor crate green after the decomposition
- [ ] Release build succeeds
- [ ] Coherent per-module commits
- [ ] Report module structure, line counts, deviations, verification

## Plan

Ordered by dependency so a name's owner moves before its consumers:

1. proposal, 2. slash, 3. settings, 4. config, 5. providers, 6. selectors,
7. context, 8. conversation, 9. draw.

Mechanical move via a line-span exporter (`inv.py`/`split.py` in the session scratch
dir): cut items and `impl Model` methods with their doc comments, write the child file,
and widen visibility only where a caller outside the child needs it.

Known deviations from the proposed names, forced by names already imported in the
parent (`use super::render`, `use crate::commands`):

- `render.rs` -> `draw.rs`
- `commands.rs` -> `slash.rs`
