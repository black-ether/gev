Agent: Pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-28 20:44:07 +0800 CST
End time: 2026-12-28 21:19:37 +0800 CST

- Outcome: Implemented all seven config follow-up items through the shared settings registry and store, with lazy non-blocking context-window detection, profile-driven timeout/recording/temperature/display settings, updated CLI flags and surfaces, and passing required Windows verification except the known pre-existing se3_embedded interrupt-guard timing failure.

## Requirements checklist

- [x] Registry-backed settings for context window, shell timeout, recording, temperature, markdown, quiet; no parallel definitions
- [x] Context window setting + ai.toml [[models]] span-edit set/unset, declared/detected/not-declared source in list
- [x] Lazy context-window detection on session start (non-blocking), field fallbacks, Ollama trained/loaded min, cache with detected comment, no manual overwrite, failure retry/no ask failure
- [x] Inactive context note once at group level in config list and reusable frontend state semantics
- [x] Default-profile system prompt warning in config set/list under default without changing composition
- [x] Shell timeout setting default 300 and flow to embedded/daemon/editor shell execution paths
- [x] Recording setting + --no-log/--log overrides; shell decoupled; quiet receipt omits missing log path; resume semantics unchanged
- [x] Temperature setting (smaller registry change noted), absent default byte-identical requests, present on embedded/daemon/editor routes
- [x] Markdown/quiet defaults with per-invocation overrides; pipes/redirects/NO_COLOR unchanged
- [x] Tests for each item and registry parity; required Windows suites and cli test targets run once each
- [x] Commit task-owned changes; archive record; clean working tree

## What changed

- `ai/src/settings.rs`: added the six registry definitions (`context_window`, `temperature`, `shell_timeout_seconds`, `recording`, `markdown`, `quiet`), `Scope::Model`, `Source::{Declared,Detected,NotDeclared}`, `Kind::Float` (canonical validated decimal text — the smaller registry change), `group_status_note`, context-window set/unset through `[[models]]`, and `cache_detected_context_window` under the same locked transaction.
- `ai/src/spanwrite.rs`: added span-preserving `upsert_model_metadata` / `remove_model_metadata` for `[[models]]`, including `# detected <date>` comments and manual-entry precedence.
- `ai/src/client/{config,models,protocol}.rs`: config fields for temperature/timeout/recording/markdown/quiet/config path, detected metadata marker, `/models` field fallbacks (`context_length`, `max_model_len`, `top_provider.context_length`), and conditional temperature request field.
- `ai/src/context_window.rs` (new): non-blocking detection fetch logic with Ollama `/api/show` + `/api/ps` minimum and unit tests.
- `ai/src/session.rs`, `session/native.rs`, `session/segments.rs`, `session/detection_tests.rs`: spawn/absorb detection at session start, arm from next round, one-time stats note, timeout field at shell preparation, lazy detection tests.
- `ai/src/profile.rs`: new profile fields, strict validation, render/edit/apply, effective default-profile loader; profile-scoped runtime settings flow into `AiConfig`.
- CLI: `config_cmd` context sources/group note/default warning; `profile_cmd` group note; `prepare`/`daemon`/`tui` effective profile resolution and config path; `ask`/`main`/`prepare`/`chat`/`command` flags `--no-log`, `--markdown`, `--no-quiet` and profile defaults; `recording` decoupled from shell; `help` rows; quiet log-path clearing; tests in `cli_ask`, `cli_model`, unit tests and updated fixtures for default recording.

## How

All new settings are registry definitions. Manual `context_window` set/unset edits the effective profile pair's `[[models]]` entry in place or appends/removes the block with span discipline; detection cache uses the same persistence lock and refuses to overwrite an existing entry. Detection runs on a worker with existing HTTP auth/redirect discipline, returns the minimum of all known Ollama values, applies to the session only after a successful fetch, and never blocks round 1. Failure produces one `TurnSummary.context_note` rendered in the stats line and is not retried until a new Session. Recording resolution is profile-driven with invocation overrides, independent of shell capability; profile defaults for markdown/quiet are applied before per-invocation flags. Shared `AiConfig` propagation gives timeout/temperature to embedded, daemon and editor session paths.

## Verification

Required Windows runs (default parallel harness, `--no-fail-fast`), each suite/target run once after the final code changes:

- `cargo test --manifest-path ai/Cargo.toml --lib --no-fail-fast`: **767 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --no-fail-fast`: **268 passed, 0 failed, 3 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --no-fail-fast`: **40 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command --no-fail-fast`: **11 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_delegate --no-fail-fast`: **26 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_model --no-fail-fast`: **6 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes --no-fail-fast`: **55 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_recovery --no-fail-fast`: **1 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_setup --no-fail-fast`: **3 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded --no-fail-fast`: **77 passed, 1 failed, 0 ignored**.

Failure verbatim from `se3_embedded`:

```
---- interrupt_guard_restores_the_previous_handler stdout ----

thread 'interrupt_guard_restores_the_previous_handler' (12920) panicked at tests\se3_embedded.rs:118:5:

thread 'child' (25216) panicked at tests\..\src\..\tests\support\se3_cases.rs:127:9:
assertion failed: start.elapsed() < Duration::from_secs(10)
```

This is the known pre-existing `interrupt_guard_restores_the_previous_handler` Windows timing failure at baseline `05c10d5`; the helper line is +1 from the baseline run because this task added the fixture's declared context window line to avoid unnecessary lazy detection during the SE3 fixture. Baseline evidence at `05c10d5` is recorded in `tasks/archive/feat-shared-settings-1228-1918.md` (same watchdog assertion at `se3_cases.rs:126`). All other required tests passed. Also verified `cargo check --manifest-path tui/Cargo.toml` succeeds. Test fixtures were updated for the intentional recording-default-on behavior and to route lazy `/models` probes separately from chat responses; new tests cover registry parity, context-window set/unset/cache/comment/source, detection field variants/absence/failure/Ollama min/non-blocking/round-2 arming/stats note, group-level inactive note, default-profile warning, timeout execution, recording profile/flags and quiet receipt, temperature bytes, and markdown/quiet flag resolution.

## Left over

- The pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` Windows timing failure remains unfixed (known baseline `05c10d5`, reproduced in the earlier task record).
- No interactive `gev config` page or editor/gevh settings-page work was in scope for this follow-up.

## Original prompt
