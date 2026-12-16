# refactor — ai/src/client.rs module split

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-16 23:59 +0800 CST
Completed:

## Original prompt

# Structural cleanup — ai/src/client.rs

Target: `ai/src/client.rs` (~8,936 lines).

Follow AGENTS.md and work against the current HEAD.

## Objective

Mechanically decompose client.rs into responsibility-based submodules while preserving behavior and the existing public API.

## Proposed structure

Keep client.rs as the parent module and public entry point.

Extract into `ai/src/client/`:

- config.rs — provider definitions, configuration types, loading, defaults and freshness checks (35–1441).
- provider_write.rs — provider TOML insertion, append outcomes and persistence helpers (1443–1878).
- models.rs — model discovery, response parsing and connection testing (1880–2307).
- credentials.rs — credential types, store interface, key resolution and endpoint validation (2309–3016).
- protocol.rs — ChatMessage, NEED, Usage, AiEvent and request serialization (3018–3212).
- transport.rs — request spawning, execution, cancellation, SSE processing and transport errors (3214–3996).
- tests.rs — existing inline test module (3999–8936).

Inspect actual dependencies before extraction. These boundaries are indicative; adjust them where necessary and proceed directly unless a substantial architectural conflict exists.

## Constraints

- Mechanical moves only. No behavior changes.
- Preserve existing external `gev_ai::client::*` import paths through re-exports.
- Preserve existing internal callers and narrowly scoped visibility.
- Preserve platform-specific attributes, credential security, cancellation semantics and logging behavior.
- Preserve comments, tests and assertions.
- No new abstractions or dependencies.
- Do not consolidate code with other engine modules.
- Do not further subdivide the extracted tests.rs.
- No native tool-call implementation or incidental bug fixes.

## Verification

Reuse an applicable recent baseline.

Use cargo check as needed during extraction.

Compare the original and resulting test inventories. Run the AI crate test suite once after extraction.

Check that the CLI and editor still compile against the unchanged client API.

No new tests, repeated full-suite runs or separate verification framework.

Commit coherent extraction units. Report the resulting structure, line counts, deviations and verification results.

Stop after completing this file. Do not push or merge.

## Requirements

- [ ] client.rs is the parent module and public entry point; config, provider_write, models, credentials, protocol, transport and tests extracted under ai/src/client/
- [ ] boundaries checked against real dependencies (adjusted where the code demands)
- [ ] tests module moved verbatim, not subdivided
- [ ] `gev_ai::client::*` external paths preserved through re-exports; internal callers unchanged
- [ ] visibility preserved (narrowed only where possible, widened only to the next visible scope)
- [ ] bodies, comments, cfg attributes, credential security, cancellation and logging semantics preserved
- [ ] no new abstractions or dependencies; no code consolidated with other engine modules
- [ ] cargo check clean during extraction; AI crate test suite green once after extraction
- [ ] test inventory unchanged
- [ ] CLI and editor compile against the unchanged client API

## Plan

1. Baseline: AI crate test inventory and suite at HEAD ccf2750.
2. Stage 1: transport.rs, protocol.rs (the upper leaf layer).
3. Stage 2: credentials.rs, models.rs.
4. Stage 3: provider_write.rs, config.rs.
5. Stage 4: tests.rs.
6. Report structure, line counts, deviations, verification.

## Progress

### Stage 1 — config.rs, provider_write.rs, protocol.rs

Ranges landed on item boundaries rather than the prompt's line hints: `AI_TEMPLATE`
ends at 1451, so config is 35–1451 and provider_write starts at 1443 (its
`AppendOutcome` doc). Each moved run is byte-identical to HEAD after reversing the
documented adjustments (1,407 + 436 + 195 lines, proof script). client.rs 6,899
lines, `cargo check --all-targets` clean; the only warnings are the five
pre-existing ones in ailog.rs/profile.rs.

Adjustments in the moved text, all mechanical:
- `super::persist::…` → `crate::persist::…`, `super::ailog::…` → `crate::ailog::…`,
  `` `super::gevcard…` `` → `` `crate::gevcard…` `` (the parent is now `client`, one
  level deeper than the crate root).
- `toml_basic_string` `pub(super)` → `pub(crate)` (it was crate-visible at the crate
  root; spanwrite.rs addresses it as `crate::client::toml_basic_string`).
- `provider_block`, `append_attempt_from_result`, `AuthMethod::parse` → `pub(super)`:
  the test module and provider_write now name them across a module boundary.

### Stage 2 — credentials.rs, transport.rs, models.rs

The remaining production code left client.rs. All six module files are byte-identical
to their HEAD ranges after reversing the preambles and the documented adjustments
(708 + 783 + 428 lines this stage). `cargo check --all-targets` clean; warnings are
still the five pre-existing ones in ailog.rs/profile.rs.

client.rs is now the crate doc, six `mod`/`pub use` pairs and the inline test module
(4,984 lines). The test module carries its own `AtomicBool` and `Duration` imports
now that the parent no longer has a `use` block to hand them over (`Arc` already
comes from the test module's own mid-module import block).

Imports the extracted modules needed: config takes none; protocol and credentials
take `config` types only; provider_write adds `std::time::Duration` and
`crate::persist`; transport adds the synchronization/std names, `config` and
`protocol`; models adds `config`, `protocol` and transport's two error-text helpers.

