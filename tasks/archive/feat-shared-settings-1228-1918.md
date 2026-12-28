Agent: Pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-28 19:18:56 +0800 CST
End time: 2026-12-28 19:39:32 +0800 CST

- Outcome: Implemented the shared settings registry/store in `gev-ai` and the non-interactive `gev config list/set/unset` surface; all required Windows runs were executed, with one pre-existing `se3_embedded` failure reproduced at baseline.

## Requirements checklist

- [x] Core settings registry in `ai/src/settings.rs` with SettingDef/Kind/Group/Scope/SettingValue/Source/SettingState/registry
- [x] Kind::Retention with keep/with-session/days:<number>, validated, number accessor for Part 2
- [x] SettingsStore state/set/reset/providers/models with locked span-edit writes, freshness, validation, cross-field rules
- [x] Tri-state shell semantics and reset no-op
- [x] Default profile materialisation; global scope ai.toml writes preserving comments; move sfx persist helper
- [x] Context-window status (active/inactive/unknown) in SettingState; tests declared/missing/unknown
- [x] Registry consumers: profile template, unknown-key message, `profile show`
- [ ] CLI `gev config list/set/unset` (+ --json, bare usage, help/main and --help-all)
- [x] Core tests: KEYS parity, defaults vs apply_profile_limits, round-trips, validation, cross-field, materialisation, global comments, external edit
- [x] CLI tests: list/set/unset happy/invalid/named profile/--json
- [x] Verification on Windows: ai lib suite, cli bin suite, every cli test target (cli_ask, cli_command, cli_delegate, cli_model, cli_pipes, cli_recovery, cli_setup, se3_embedded)

## What changed

- `ai/src/settings.rs` (new): registry of all 22 settings with labels, groups, kinds (`Pick`, `Bool`, `Int`, `Text`, `LongText`, `List`, `Provider`, `Model`, `Retention`), scopes, descriptions, defaults, validation/parsing, retention day helpers, `SettingValue`, `Source`, `SettingStatus`, `SettingState`, `ProviderChoice`, `SettingsStore` (`state`, `set`, `reset`, `providers`, `models`, `load_profile`), default-profile materialisation, global `ai.toml` span edits, and `persist_sfx`.
- `ai/src/profile.rs`: profile key validation and unknown-key message now derive from the settings registry; `profile_template` is generated from the registry; added settings-core helpers for default-file reads/writes and top-level scalar editing; existing profile/update semantics preserved.
- `ai/src/lib.rs`: exported `settings`.
- `cli/src/config_cmd.rs` (new): `gev config list [profile] [--json]`, `gev config set [profile] <key> <value>`, `gev config unset [profile] <key>`, bare config usage, default profile assignment lookup, grouped output and JSON shape with status/reason.
- `cli/src/profile_cmd.rs`: `gev profile show` renders setting rows from `SettingsStore::state`; shell tri-state wording/status comes from the core state.
- `cli/src/prepare.rs`, `cli/src/sfx.rs`: `--sfx`/`--no-sfx` persistence moved into the core `persist_sfx`; the old CLI helper and its test were removed.
- `cli/src/help.rs`, `cli/src/main.rs`: config route restored, main help lists `gev config`, `--help-all` lists config list/set/unset.
- Tests added/updated in `ai/src/settings.rs`, `cli/src/config_cmd.rs`, `cli/src/profile_cmd.rs`, `cli/src/tests.rs`, and `cli/tests/cli_model.rs`.

## How

- The registry is the single definition; profile parsing derives its allowed top-level keys from it, unknown-key errors list every profile registry key, and the template iterates profile-scope definitions.
- `SettingsStore` reads profiles and `ai.toml` fresh on every call. Named profile writes use the existing `update_profile` locked transaction; built-in `default` materialises `profiles/default.toml` from the generated template header plus the changed key on first set and otherwise edits through the same locked transaction. Global writes use the same comment-preserving top-level scalar span editor under the persistence lock.
- Core validation enforces kinds/ranges/choices/list entries/retention syntax before writes; profile re-parsing enforces model/provider and collapse target/trigger cross-field rules inside the transaction so refusals write nothing. The store re-reads and returns the resulting state after every set/reset.
- Context-window status is computed from the effective provider/model pair against declared `[[models]]` entries: active when declared, inactive with the missing declaration reason when known but undeclared, unknown with reason when the model cannot be determined. It is stored on every `SettingState`, shown in CLI list output for context-window settings, and included in `--json` (`status` plus `reason`).
- `Kind::Retention` validates through the existing `SegmentRetention::parse`; canonical `days:N` values display/save unchanged, and `SettingValue::retention_days` / `parse_retention_days` / `retention_days_choice` expose the number separately for Part 2.
- `cli/config_cmd.rs` only parses arguments, resolves the default assignment/profile, calls the core, and renders core state; it never constructs `ProfileChanges`.

## Verification

Required Windows runs (default parallel harness, `--no-fail-fast`), each suite/target run once:

- `cargo test --manifest-path ai/Cargo.toml --lib --no-fail-fast`: **755 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --no-fail-fast`: **266 passed, 0 failed, 3 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --no-fail-fast`: **36 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command --no-fail-fast`: **11 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_delegate --no-fail-fast`: **26 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_model --no-fail-fast`: **5 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes --no-fail-fast`: **55 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_recovery --no-fail-fast`: **1 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_setup --no-fail-fast`: **3 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded --no-fail-fast`: **77 passed, 1 failed, 0 ignored**.

Failure verbatim from `se3_embedded`:

```
---- interrupt_guard_restores_the_previous_handler stdout ----

thread 'interrupt_guard_restores_the_previous_handler' (13524) panicked at tests\se3_embedded.rs:118:5:

thread 'child' (28068) panicked at tests\..\src\..\tests\support\se3_cases.rs:126:9:
assertion failed: start.elapsed() < Duration::from_secs(10)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

Pre-existing evidence: the failing test file and its support/interrupt code are untouched by this task. An isolated diagnostic rerun on the task tree reproduced the same failure. An isolated run of the unchanged baseline commit `05c10d5` in a disposable worktree also reproduced the exact same failure:

```
thread 'interrupt_guard_restores_the_previous_handler' (26092) panicked at tests\se3_embedded.rs:118:5:

thread 'child' (29528) panicked at tests\..\src\..\tests\support\se3_cases.rs:126:9:
assertion failed: start.elapsed() < Duration::from_secs(10)
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 78 filtered out; finished in 10.20s
```

The disposable baseline worktree and its scratch target were removed after evidence capture. No other failures occurred.

## Left over

- Part 2 (interactive `gev config` page), editor/gevh rendering, and wiring default.toml into all legacy resolution paths remain out of scope for this part.
- The pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` Windows failure remains unfixed; it reproduces identically at baseline `05c10d5`.

## Original prompt
