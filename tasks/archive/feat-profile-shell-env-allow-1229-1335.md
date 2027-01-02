Agent: Pi
Start time: 2026-12-29 13:34:58 +0800
End time: 2026-12-29 13:45:21 +0800

- Outcome: Per-profile shell environment allowlist implemented with resumed-session rule preservation; focused tests and all-target checks pass; committed and pushed.

## Requirements checklist

- [x] Add a per-profile exact-name shell environment allowlist (`shell_env_allow`, empty by default) that restores filtered names.
- [x] Ensure only user-owned profile configuration can set the allowlist.
- [x] Ensure resumed sessions keep the environment rules they started with; report if the current design cannot support that.
- [x] Cover suffix/mixed-case filtering, allowlist restoration, provider-credential exclusion, ordinary variables such as PATH, profile-only setting, and resume behavior in tests.
- [x] Update user documentation for the per-profile allowlist and its default.
- [x] Run focused tests and all-target checks; commit and push once, without watching or polling CI.

## What changed

- Replaced the global `ai.toml` `shell_env_allowlist` setting with the per-profile `shell_env_allow` setting (exact names; TOML array or comma-separated string; empty by default). Profile parsing, rendering/capture, editing, settings registry, `gev config set/unset`, and profile capture all carry it.
- Profile `shell_env_allow` flows into `AiConfig` via profile application; global `ai.toml`/state/project/model input cannot set it.
- Embedded recorded resume persists the session's starting allowlist in `state.json` and applies it before shell preparation; daemon retained sessions store their starting allowlist and provider credential exclusions in `RetainedSession` and reuse them on resume without re-reading changed profile rules.
- Updated daemon client filtering to read the selected profile's allowlist and keep global `ai.toml` unable to set it.
- Updated README, `docs/tui/AI.md`, and the profile template/help documentation for the per-profile example `GITHUB_TOKEN`, empty default, profile-only ownership, and resumed-session rule preservation.

## How

- Removed global allowlist parsing from `ai/src/client/config.rs` and added `shell_env_allow` to the strict profile schema in `ai/src/profile.rs`, applied by `apply_profile_limits`.
- Added `shell_env_allow` to `AiConfig`; `shell_scope::prepare_from_source` passes it to the existing shared `filter_secret_environment` function, preserving provider credential exclusions and output redaction behavior.
- Added `shell_env_allow` persistence to `Session`/`PersistedState` and an override helper in `cli/src/session_cmd.rs` so `gev session resume` keeps the rules captured at session start; old state files without the field fall back to current profile rules once and then persist them.
- Extended `RetainedSession` with stored allowlist and credential-variable rules; daemon resume re-applies those stored rules rather than the newly resolved profile allowlist.

## Verification

- `cargo check --all-targets` passed for root (`rrg`), `ai/`, `cli/`, and `tui/`.
- `cargo test --manifest-path ai/Cargo.toml --lib secret_env` passed (2/2).
- `cargo test --manifest-path ai/Cargo.toml --lib shell_env_allow` passed (profile parse/render/edit/resolve and profile-only config tests).
- `cargo test --manifest-path ai/Cargo.toml --lib settings::tests` passed (11/11).
- `cargo test --manifest-path ai/Cargo.toml --lib resumed_session_keeps -- --nocapture` passed; `state_round_trips`/resume tests and full focused profile `nt1_step4_profile_tests` (15/15), `exec::tests` (11/11), and `raw_credential_shaped_output_is_never_scrubbed` passed.
- `cargo test --manifest-path cli/Cargo.toml --bin gev secret_name_filter_applies -- --nocapture`, `daemon_client_allowlist`, `daemon_server_filter`, `resumed_session_shell_rules`, `se3_c1` (4 passed, 1 ignored pseudo-terminal), `daemon::tests` (22/22), `profile_cmd::tests` (11/11), and `config_cmd::tests` (4/4) passed.
- `git diff --check` passed.
- New `#[cfg(unix)]` daemon raw integration test was updated/compiled conceptually for Unix but not executed on this Windows host; its covered behaviors are also unit-tested on Windows.

## Left over

- CI was not watched or polled per instruction.
- Recorded session state written before this change lacks a persisted allowlist and falls back to the current profile rules on its first resume, then persists them.

## Original prompt


addendum 
- A per-profile allowlist of exact variable names (for example
  shell_env_allow) restores what is needed. Empty by default;
  only user-owned profile config can set it. Resumed sessions
  keep the environment rules they started with; report if the
  current design cannot support that.
start a new flowork task
