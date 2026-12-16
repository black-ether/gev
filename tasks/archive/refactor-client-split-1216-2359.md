# refactor — ai/src/client.rs module split

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-16 23:59 +0800 CST
Completed: 2026-12-17 00:33 +0800 CST

## Report

Outcome: done.

What changed: `ai/src/client.rs` (8,936 lines at HEAD ccf2750) is now the
module's parent file — crate doc, `mod` list, re-exports and `#[cfg(test)]
mod tests;` (45 lines). Seven files under `ai/src/client/` carry the code, none
of them changed beyond their own import preamble and the adjustments listed
below:

    file                  lines   what it owns
    client.rs                45   crate doc, mod list, pub use re-exports, tests decl
    client/config.rs      1,407   defaults, ContextPolicy/AuthMethod/Provider/
                                  AiConfig/AiProviders, config_for, blocked_config,
                                  freshness, load/ensure template, AI_TEMPLATE
    client/provider_write.rs 440  AppendOutcome/AppendGate/AppendFailure/
                                  AppendAttempt, provider_block, the gevcard-header
                                  rule, append_gate and the append entry points
    client/models.rs        437   ModelInfo, parse_models, spawn/list_models(_stored),
                                  ModelsStep/ChatStep/ConnectionReport, test_connection
    client/credentials.rs   710   StoreError, CredentialSecret/Envelope/Error,
                                  StoreWrite/DeleteOutcome, CredentialStore,
                                  KeyResolution, resolve_* key paths,
                                  EndpointOrigin and stored-destination validation
    client/protocol.rs      197   ChatMessage, Need/parse_need, Usage, AiEvent,
                                  build_request_body, request_body_bytes
    client/transport.rs     791   spawn_request(_traced/_with_facts), run_request,
                                  RequestFacts, cancellation, SSE processing, the
                                  transport error texts
    client/tests.rs       4,938   the moved inline test module (not subdivided)

How: mechanical extraction from the pinned baseline ccf2750, in three commits —
(config, provider_write, protocol), (credentials, transport, models), (tests).
Every range was cut on an item boundary with its doc comments; each extracted
file opens with only the imports it needed. `client.rs` keeps `pub use
self::<module>::*;` for all six production modules, so every existing
`gev_ai::client::X` path (and `crate::client::X` inside the crate) still
resolves — including the crate-visible `AppendGate`, `append_gate`,
`is_gevcard_header_line` and `toml_basic_string` that `manage.rs`,
`gevcard/` and `spanwrite.rs` address.

Verification:
- Move proof against `git show ccf2750:ai/src/client.rs`: every module file
  equals its HEAD slice verbatim after reversing the preamble and the listed
  substitutions — config 1,407, provider_write 436, models 428, credentials 708,
  protocol 195, transport 783 lines (3,957 lines, no mismatch). tests.rs equals
  the inline module body dedented by exactly four spaces, plus the two std
  imports and one blank line the parent's `use` block used to supply
  (4,938/4,938 lines match; raw-string fixtures at column 0 untouched).
- Test inventory: `cargo test --lib -- --list` sorted, `diff` against the
  pre-change baseline is empty — 327 unit tests, 95 of them `client::tests::*`.
- AI crate suite, `cargo test --all` on the final tree: 327 lib tests and 38
  integration tests (11/5/2/16/3/1), 0 failed, 0 ignored.
- `cargo check --all-targets` in `ai/`: 0 errors; 5 warnings, all pre-existing
  in `ailog.rs`/`profile.rs` (none in `client/`).
- CLI `cargo check --all-targets`: 0 errors (7 warnings, all in cli's own
  files); editor `cargo check --all-targets`: 0 errors (3 warnings, all in
  tui's own code). Both compile against the unchanged client API.
- `cargo doc --no-deps`: builds, no unresolved intra-doc links. The nine
  remaining "links to private item" warnings are the pre-existing class
  (public doc → `pub(crate)`/private sibling; item visibility unchanged).
- `#[cfg]` attributes in the file: one before and after (`#[cfg(test)]` on the
  test module). client.rs carries no platform-specific code.

Deviations (all mechanical, each forced by the move):
- Boundaries: config is 35–1451, not 35–1441 (the `AI_TEMPLATE` raw string ends
  at 1451); provider_write starts at 1443 on its doc comment, and the remaining
  starts sit one line later than the prompt's hints for the same reason. No item
  was split.
- `toml_basic_string`: `pub(super)` → `pub(crate)`. It was crate-visible at the
  crate root; `spanwrite.rs` keeps using it as `crate::client::toml_basic_string`.
- `provider_block`, `append_attempt_from_result` and `AuthMethod::parse` →
  `pub(super)`: the test module (and provider_write, for `parse`) now names them
  across a module boundary. Nothing widened beyond `client`'s own subtree.
- `http_error_message` and `friendly_transport_error` → `pub(super)`: models.rs
  composes those two error texts.
- `super::persist::…`, `super::ailog::…` and the `super::gevcard…` prose →
  `crate::…`: the parent is now `client`, one level below the crate root.
- Two doc links in models.rs (`build_request_body`, `resolve_provider_key_live`)
  got explicit `crate::client::…` targets; they named siblings in the
  single-module file.
- The test module carries `use std::sync::atomic::AtomicBool;` and `use
  std::time::Duration;` itself (the parent's `use` block no longer exists to
  hand them over); `Arc` already came from the test module's own mid-module
  import block.
- `client.rs` gained one comment line above the re-exports stating why they are
  there. No other new text exists beyond the import preambles.

Left over:
- Clippy was not run (not in the requested verification set); `cargo check`
  reports no new warnings, including unused imports.
- `cargo fmt --check` is already red repo-wide at HEAD (per the previous split's
  record), so it is not a gate and `cargo fmt` was deliberately not run: the
  move is byte-faithful and formatting would bury the diff.
- Pre-existing uncommitted changes (`tasks/archive/*.md`, `.vscode/`) were left
  untouched and unstaged.
- Not pushed or merged, as instructed.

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

- [x] client.rs is the parent module and public entry point; config, provider_write, models, credentials, protocol, transport and tests extracted under ai/src/client/
- [x] boundaries checked against real dependencies (adjusted where the code demands)
- [x] tests module moved verbatim, not subdivided
- [x] `gev_ai::client::*` external paths preserved through re-exports; internal callers unchanged
- [x] visibility preserved (narrowed only where possible, widened only to the next visible scope)
- [x] bodies, comments, cfg attributes, credential security, cancellation and logging semantics preserved
- [x] no new abstractions or dependencies; no code consolidated with other engine modules
- [x] cargo check clean during extraction; AI crate test suite green once after extraction
- [x] test inventory unchanged
- [x] CLI and editor compile against the unchanged client API

## Plan

1. Baseline: AI crate test inventory and suite at HEAD ccf2750.
2. Stage 1: config.rs, protocol.rs, provider_write.rs.
3. Stage 2: credentials.rs, transport.rs, models.rs.
4. Stage 3: tests.rs.
5. Report structure, line counts, deviations, verification.

## Progress

### Baseline

HEAD ccf2750. `cargo test --lib -- --list`: 327 tests (95 in `client::tests`).
Dependency scan: config depends on nothing (only `crate::aistate`, `crate::persist`);
protocol and credentials take config types; provider_write adds `std::time::Duration`
and `crate::persist`; transport adds the std synchronization names, config and
protocol; models adds transport's two error-text helpers. A clean DAG, so the
prompt's boundaries held apart from the line hints.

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

client.rs was then the crate doc, six `mod`/`pub use` pairs and the inline test module
(4,984 lines). The test module carries its own `AtomicBool` and `Duration` imports
now that the parent no longer has a `use` block to hand them over (`Arc` already
comes from the test module's own mid-module import block).

### Stage 3 — tests.rs

The 4,935-line inline `#[cfg(test)] mod tests` body became `client/tests.rs`,
dedented by exactly four spaces; the raw-string fixture lines that start at column 0
stayed untouched (4,938/4,938 lines compared, all matching). `use super::*;` stays
the file's first line, followed by the two std imports the parent used to provide.

Two doc links surfaced as unresolved once models.rs was its own module
(`build_request_body`, `resolve_provider_key_live`); they now carry explicit
`crate::client::…` targets. `cargo doc --no-deps` then reports no unresolved links.

client.rs is 45 lines: crate doc, six `mod` declarations, `#[cfg(test)] mod tests;`
and the six `pub use` re-exports.
