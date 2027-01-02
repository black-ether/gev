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


Follow Flowork.
Implement a shared settings core in gev-ai plus a non-interactive  
`gev config list/set/unset` command. No interactive page, no new  
dependencies. This is Part 1 of 2; Part 2 (interactive page) builds on  
this core, and the editor/gevh will render over it later, so the core  
API must not leak CLI assumptions.

## Why

Profile settings are defined in ~5 drifting places (Profile fields,  
KEYS + unknown-key message, parse/validate, render/template,  
ProfileChanges, profile show, editor rows). One registry in gev-ai  
becomes the single definition; consumers read it.

## Core: `ai/src/settings.rs`

pub struct SettingDef {
    pub key: &'static str,         // TOML key
    pub label: &'static str,       // user-facing name
    pub group: Group,              // Model | Shell | Display | Context | Limits | Global
    pub kind: Kind,
    pub scope: Scope,              // Profile | Global (ai.toml)
    pub description: &'static str,
}
pub enum Kind {
    Pick(&'static [&'static str]),
    Bool,                          // capabilities.shell, tri-state
    Int { min: u64, max: u64 },
    Text,
    LongText,                      // system_prompt_extra
    List,                          // comma-separated, per-entry validated
    Provider,
    Model,
}
pub enum SettingValue { Pick(String), Bool(bool), Int(u64), Text(String), List(Vec<String>), Unset }
pub enum Source { Profile, Default, Global }
pub struct SettingState {
    pub def: &'static SettingDef,
    pub value: SettingValue,       // effective
    pub source: Source,
    pub display: String,           // core-formatted; frontends never reformat
}
pub fn registry() -> &'static [SettingDef];

pub struct SettingsStore { /* profiles dir + ai.toml path */ }
impl SettingsStore {
    pub fn state(&self, profile: &str) -> Result<Vec<SettingState>, ProfileError>;
    pub fn set(&self, profile: &str, key: &str, value: SettingValue)
        -> Result<SettingState, ProfileError>;
    pub fn reset(&self, profile: &str, key: &str)
        -> Result<SettingState, ProfileError>;
    pub fn providers(&self) -> Vec<ProviderChoice>;   // from ai.toml
    // models(): fetch provider /models via existing client code,
    // Err when unreachable (caller falls back to free text)
}

`set` writes one key immediately through the existing locked  
transaction (`update_profile` / span edit, comments preserved),  
validates first, writes nothing on refusal, re-reads and returns the  
new state. Frontends never construct `ProfileChanges`.

## Registry contents (label / key / kind / default)

Model: Provider/`provider`/Provider; Model/`model`/Model;  
System prompt/`system_prompt_extra`/LongText/empty;  
Editor context/`context_policy`/Pick(view,none)/view.  
Shell: Shell execution/`capabilities.shell`/Bool tri-state/on;  
Textual tool calls/`textual_tool_calls`/Pick(off,execute)/off;  
Parallel shell calls/`max_parallel_shell_calls`/Int 1–32/10.  
Display: Reasoning lines/`reasoning_lines`/Int 0–11/0;  
Sound effects/`sfx`/Pick(off,on)/off, ****global scope****.  
Context: Context management/`context_management`/Pick(checkpoint,off)/checkpoint;  
Checkpoint starts at/`checkpoint_activation_percent`/Int 1–99/7;  
Checkpoint every/`checkpoint_interval_rounds`/Int ≥1/5;  
Collapse starts at/`collapse_trigger_percent`/Int 1–99/50;  
Collapse down to/`collapse_target_percent`/Int 1–99/40;  
Protect recent segments/`collapse_protect_recent_segments`/Int ≥0/1;  
Trim long results/`intelligent_tool_result_trim`/Pick(on,off)/on;  
Trim threshold/`intelligent_tool_result_trim_threshold_bytes`/Int/8192;  
Trim bypass extensions/`intelligent_tool_result_trim_bypass_extensions`/List/empty;  
Trim bypass paths/`intelligent_tool_result_trim_bypass_paths`/List/empty.  
Limits: Inline output bytes/`max_inline_output_bytes`/Int/51200;  
Inline output lines/`max_inline_output_lines`/Int/2000.  
Global: Segment retention/`segment_retention`/Pick(keep,with-session,days:N)/keep,  
****global scope**** (days:N validated as today).

Descriptions: one short line each, from the existing field docs.

## Semantics the core owns

- Tri-state shell: omitted is `Unset`, display `on (default)`;  
    explicit false displays `off (standing opt-out)`; explicit true  
    `on`. Never display omitted as disabled. `reset` clears the key.
- Cross-field: `collapse_target_percent < collapse_trigger_percent`  
    on the effective pair; provider/model pair rules as today  
    (clearing provider while model stands refuses). Refusal writes  
    nothing, error names the fields.
- `reset` = remove key, back to intrinsic default; resetting an  
    unset key is a no-op success.
- First write under built-in `default` materialises  
    `profiles/default.toml` (template header + the one key).  
    Assignment semantics unchanged.
- Global-scope writes go to ai.toml with the same comment-preserving  
    span-edit discipline. Move the existing cli sfx persist helper  
    into the core; cli `--sfx/--no-sfx` keeps working through it.
- Values are read fresh from file on every `state`/`set` — no  
    caching; external TOML edits are visible on next read.
- When the profile's provider and model have no declared
  `context_window`, mark the checkpoint and collapse settings as
  inactive, with the reason. Don't change their stored values. Add
  a field to `SettingState` for this status, so the CLI, `--json`
  and Part 2 all show it. If the model can't be determined, say the
  status is unknown. Test declared, missing and unknown cases.

- `segment_retention` needs its own kind, `Kind::Retention`, with
  choices `keep`, `with-session` and `days:<number>`, validated
  exactly as today. An existing `days:30` must display and save
  correctly. Test valid values, and reject `days:N`, `days:` and
  non-numbers. The API must let Part 2 ask for the number
  separately.

## Consumers switched to the registry (same commit series)

- Profile template (`profile_template`) generated from registry.
- Unknown-key error message lists registry keys.
- `profile show` renders from `SettingsStore::state`.  
    Behaviour and wording stay equivalent; update tests that pin them.

## CLI: `gev config`

- `gev config list [profile]` — grouped rows: label, effective  
    value, `(profile)`/`(default)`/`(global)` source. Default profile  
    argument = currently assigned. `--json` emits the same as JSON  
    (key, label, group, value, source).
- `gev config set [profile] <key> <value>` — validate + write,  
    print `key = value (profile <name>)`. Invalid refuses, exit 2,  
    named error, nothing written.
- `gev config unset [profile] <key>` — reset, print resulting  
    `key = <default> (default)`.
- Bare `gev config` prints usage for now (Part 2 makes it the page).
- Help: add `config` to the main help command list and `--help-all`  
    with list/set/unset rows.

## Tests

Core: registry↔KEYS parity (every profile key has a def, every  
profile-scope def is a real key; capabilities.shell accounted);  
registry defaults match `apply_profile_limits` outcomes; set/reset  
round-trip per kind incl. tri-state shell (unset→false→reset),  
LongText with newlines, List validation; cross-field refusal writes  
nothing; default materialisation; global set/reset preserves ai.toml  
comments; external edit visible on re-read.  
CLI: list/set/unset happy + invalid + named profile + --json shape.

Run on Windows, once each: ai lib suite, cli bin suite, and every cli  
test target — cli_ask, cli_command, cli_delegate, cli_model,  
cli_pipes, cli_recovery, cli_setup, se3_embedded. Report counts per  
target and any failure verbatim; a known pre-existing failure must  
be named as such with evidence, not silently skipped.
