Agent: Pi
Start time: 2026-12-26 14:50 +0800
End time: 2026-12-26 14:59 +0800

- Outcome: Added the optional strict `[[models]]` declaration to `ai.toml` and carried the matched declared `context_window` onto effective `AiConfig` through resolution; no display or `/models` consumer was added.

## Requirements checklist

- [x] Add optional strict `[[models]]` list to `ai.toml` entries with required `provider`, `model`, `context_window`.
- [x] Reject non-positive/non-integer windows, unknown entry keys, duplicate provider+model pairs at config load; name offending entry.
- [x] Keep entries naming unconfigured provider/model inert, not errors.
- [x] Carry matched `context_window` on effective `AiConfig` in shared resolution after profile overrides; `None` when unmatched.
- [x] Do not consult `/models` at ask time and make no display/consumer changes.
- [x] Add parsing/validation/resolution tests for shared, profile, embedded and daemon paths.
- [x] Verify Windows natively once each: gev-ai lib, se1_shell, se1_embedded_log, cli_pipes; report counts and exit codes.
- [x] Commit on feat/parallel-execution, archive task record, leave tree clean, push.

## What changed

- `ai/src/client/config.rs`: added `ModelMetadata`, strict `[[models]]` parsing/validation, `AiProviders::models`/`model_errors`, checked loaders (`from_toml_str_checked`, `load_from_checked`), `context_window_for`, and `AiConfig::context_window: Option<u64>` populated by resolution.
- `ai/src/profile.rs`: named-profile resolution and invocation overrides recompute the declared window from the final provider + model pair.
- `cli/src/prepare.rs`: embedded preparation uses the checked config loader and recomputes the window after a one-off `--model` override; daemon dispatch shares `resolve_selection`.
- `cli/src/daemon.rs`: dispatch-time resolution uses the checked config loader.
- Tests: `ai/src/client/tests.rs` (valid entry, zero/negative/non-integer rejection, unknown key, missing fields, duplicate ambiguity, inert unmatched entries, override lookup), `ai/src/profile.rs` (profile/override lookup), `cli/src/tests.rs` (embedded path), `cli/src/daemon.rs` (daemon path), `cli/tests/cli_pipes.rs` (binary-level strict rejection and inert unmatched entry). Updated exhaustive `AiConfig` test literals in `ai/tests/ai_client.rs`, `ai/tests/ai_native_wire.rs`, `tui/src/app/tests.rs`.

## How

`AiFile.models` is retained as a raw TOML value so validation can inspect each entry directly and report errors naming the entry (index plus available provider/model spellings). All three keys are required; unknown keys reject; `context_window` must be a positive integer; duplicate provider+model pairs reject as ambiguous. Entries are matched only against effective provider/model pairs, so unconfigured provider or model names load inert. The ask paths (embedded `prepare_for_backend` and daemon `resolve`) load through the checked parser, while the existing tolerant loader records `model_errors` and keeps its prior fallback contract. Resolution sets `AiConfig.context_window` from the declared table after provider/model selection and overrides, and leaves it `None` when no pair matches.

## Verification

Windows native only; no WSL/Linux test, build, or verification was run. Each named suite was run once at the final revision:

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 687 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 84 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 54 passed, 0 failed, 0 ignored.

## Left over

- The new CLI unit tests in `cli/src/tests.rs` and `cli/src/daemon.rs` were not executed locally because the firm verification scope named only the four suites above; full CLI test targets and Linux verification remain for CI/separate verification.
