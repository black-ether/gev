Agent: pi
Start time: 2027-01-01 23:35:26 +0800
End time: 2027-01-01 23:41:23 +0800

- Outcome: Added profile setting `turn_timeout_s` (default 0 = no cap); positive values preserve the previous non-execution turn timeout, including the shell-aware NonExecutionBudget.

## Requirements checklist

- [x] Profile setting `turn_timeout_s`, default 0 = no cap; positive caps as today.
- [x] Wire through shared settings registry/store, config list/set, config page.
- [x] Keep NonExecutionBudget machinery for positive values.
- [x] Necessary tests only: default no timeout; set value still times out.
- [x] Run Windows-native named suites once.

## What changed

- `ai/src/client/config.rs`: added `DEFAULT_TURN_TIMEOUT_S = 0` and `AiConfig::turn_timeout_s`.
- `ai/src/profile.rs`: added profile field parse/render/capture/edit/validation and resolution into `AiConfig`.
- `ai/src/settings.rs`: registered `turn_timeout_s` (Limits, integer >= 0, default 0) with state, set/reset and template wiring.
- `cli/src/session_driver.rs`: derives an optional timeout from `cfg.turn_timeout_s`; zero leaves both the shell budget and non-shell deadline unset; positive values keep the existing budget/deadline behavior.
- `cli/src/daemon.rs`: removed the 300 s client read-timeout cap on ask/attach streams so the default no-cap behavior is not reintroduced at IPC; post-Finished release wait remains bounded.
- `cli/src/profile_cmd.rs`: profile capture writes the resolved `turn_timeout_s`.
- Test fixtures updated for the new `AiConfig` field; added the default-uncapped driver test and made the existing set-timeout driver test configure `turn_timeout_s = 300`.

Config list/set and the config page need no key-specific code: both render and edit the shared settings registry/store, so the new registry entry appears automatically.

## How

`turn_timeout_s = 0` maps to `Driver::turn_timeout = None`, so neither `NonExecutionBudget` nor the non-shell deadline is created. A positive value maps to `Some(Duration::from_secs(value))`, creating `NonExecutionBudget` for shell-capable drives and the elapsed deadline for non-shell drives exactly as before. The daemon socket no longer imposes a fixed 300 s wait before completion.

## Verification

- `cargo check --manifest-path ai/Cargo.toml --all-targets` — passed.
- `cargo check --manifest-path cli/Cargo.toml --all-targets` — passed.
- `cargo check --manifest-path tui/Cargo.toml --all-targets` — passed.
- Windows-native named suites once:
  - `cargo test --manifest-path ai/Cargo.toml --lib settings::tests` — 15 passed, 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --lib runtime_settings_resolve_and_apply_to_config` — 1 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev session_driver::budget_tests` — 2 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev default_turn_timeout_is_uncapped` — 1 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev shell_driver_captures_and_retires_a_redispatch_when_time_or_interrupt_wins` — 1 passed, 0 failed.

## Left over

- Full cross-platform suites and CI were not run (only the named affected suites above, per the assignment).
- Pre-existing uncommitted `AGENTS.md` modification is owner-owned and was left untouched/uncommitted.

## Original prompt

Follow Flowork. Branch feat/edit-native-cli. Disable turn non-execution time cap by default.

Current: TURN_TIMEOUT 300s hardcoded in cli/src/session_driver.rs, budget counts model thinking/generation, excludes shell execution. Slow models hit it mid-task after many rounds.

Change: profile setting `turn_timeout_s`, default 0 = no cap. Positive value caps as today. Wire through shared settings registry/store, config list/set, config page. Keep NonExecutionBudget machinery for when set.

Tests: only necessary — default no timeout, set value still times out. Windows-native named suites once.
