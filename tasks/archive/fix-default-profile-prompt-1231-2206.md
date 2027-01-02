Agent: pi
Start time: 2026-12-31 22:06:54 +08:00
End time: 2026-12-31 23:01:13 +0800

- Outcome: Completed locally on feat/daemon-jobs. The default and named profiles now share one ordinary profile path for loading, validation, resolution, editing, prompt composition, migration and runtime application. Legacy profile resolution was retired, legacy settings migrate idempotently into profiles/default.toml without overwriting explicit values, and affected Windows-native suites pass.

## Requirements checklist

- [x] Inspect existing working-tree diff and task record; classify completed, incomplete and redundant changes; reuse valid work.
- [x] Unify default and named profiles on one loading, validation, resolution, editing and runtime-application path; default is ordinary and only auto-selected when none is specified.
- [x] Migrate legacy profile settings (`ai.toml` provider/model/system_prompt_extra/context_policy and legacy default-profile state selection/model) into `profiles/default.toml` non-destructively and idempotently; preserve genuinely global settings separately and never lose or silently overwrite user settings.
- [x] Remove obsolete default-profile branches and legacy `ai.toml`/state profile-resolution machinery across engine and hosts.
- [x] Apply identical system-prompt composition to default and named profiles; preserve host-specific instructions and `gev -c` (CliCommand) layer-1 exclusion; align `layer1_applied` and recorded effective wire facts.
- [x] Ensure configuration display, editing and outbound requests agree across CLI, daemon and editor.
- [x] Add targeted tests for migration, configuration resolution, editing and actual outbound payloads.
- [x] Run affected local suites once on Windows-native; investigate failures.
- [x] Commit and push completed implementation; archive/complete task record; report architecture, migration behavior, removed legacy paths and remaining `ai.toml` dependencies.

## What changed

`ai/src/profile.rs`, `ai/src/settings.rs`: made `default` an ordinary profile name (removed `ReservedName` and the special/display-only paths), added the one-time lazy migration into `profiles/default.toml`, unified settings/profile writes and resolution through the shared profile functions, and removed `ProfileSource` plus legacy default-root settings routing.

`ai/src/client/config.rs`, `ai/src/context.rs`, `ai/src/session.rs`, `ai/src/ailog.rs`, `ai/src/ailog/embedded.rs`, `ai/src/lib.rs`: removed `AiProviders::resolve_for_use` and obsolete default-profile resolution/mode branches, preserved layer-1 composition rules and `CliCommand` exclusion, and recorded profile source uniformly as `file` instead of a default-only `builtin` branch.

`cli/src/prepare.rs`, `cli/src/prepare/shell_scope.rs`, `cli/src/ask.rs`, `cli/src/model_cmd.rs`, `cli/src/setup.rs`, `cli/src/profile_cmd.rs`, `cli/src/config_cmd.rs`, `cli/src/config_ui.rs`, `cli/src/main.rs`: routed CLI resolution, model listing/status/use/add, first-run setup, shell scope filtering and profile management through active profiles and `resolve_profile_config`; selection/model picks now write to the selected profile (including `default`); removed default-only routing and obsolete profile special cases.

`tui/src/app/ai_panel/config.rs`, `selectors.rs`, `providers.rs`, `settings.rs`: editor resolution, provider/model selection, add/edit flows and settings edits now use the active ordinary profile and shared profile APIs; default rows edit `profiles/default.toml`; host shell default handling matches CLI; unattached non-persistent test hosts use an explicit in-memory fallback instead of writing the GUI profile tree.

`ai/src/manage.rs`, `ai/src/manage/edit.rs`, `ai/src/manage/remove.rs`: provider removal considers profile selections, and provider renames migrate selections in all profile files through the ordinary profile editor.

`ai/src/profile.rs`, `ai/src/settings.rs`, `ai/tests/*`, `cli/src/tests.rs`, `cli/tests/*`, `tui/src/app/tests/*`, `tui/tests/ai_a7a.rs`: updated characterization tests and added coverage for migration/idempotence/conflicts, unified default profile edits/resolution, provider rename/removal with profile selections, daemon profile change, CLI default/named/empty extra outbound payloads, and `gev -c` layer-1 exclusion.

## How

Every profile, including `default`, is now loaded exclusively from `profiles/<name>.toml`. The only default-specific runtime rule is automatic selection when no profile is named; before materialization it resolves as an empty profile and is created lazily on first edit/migration/selection write. All hosts now assemble providers through `AiProviders::merged_with_state`, resolve through `profile::resolve_profile_config` and `profile::apply_profile_overrides`, and apply the same limits, prompt and toggles from the resolved `Profile`.

Migration runs on profile load. It reads legacy profile fields from `ai.toml` (`provider`, `model`, `system_prompt_extra`, `context_policy`, excluding flat-provider compatibility cases) and legacy default selection/model overrides from `state.toml` (`ai_provider`, `ai_models`), filling only missing fields in `profiles/default.toml`. Existing explicit profile values always win. `ai.toml` keys are removed only after the profile write succeeds and only when their value is represented in the profile; conflicting legacy keys remain rather than being silently discarded. `state.toml` is left untouched. Once migrated keys are gone, subsequent loads are no-ops.

Obsolete legacy profile-resolution machinery and branches were removed: `ProfileError::ReservedName`, `ProfileSource`, `AiProviders::resolve_for_use`, default-profile `ai.toml` root settings routing, the default-only config UI/CLI/model resolution paths, and the `profile_source = "builtin"` branch. System-prompt composition stays identical for default and named profiles; host layer 2 and `CliCommand` layer-1 exclusion are unchanged. `layer1_applied` and per-turn effective records still report configured vs applied prompt facts truthfully.

Remaining `ai.toml` dependencies are genuinely shared infrastructure: provider definitions and credential references, the credential-store policy, global settings (`log_dir`, `sfx`, `segment_retention`, `daemon_provider_keys`, `[[models]]` metadata), template/provider-management operations, legacy-field parsing/migration and legacy selector cleanup compatibility. Runtime profile resolution no longer reads legacy `ai.toml` profile fields or legacy state selection/model overrides.

## Verification

All verification was Windows-native at the final revision unless noted.

- `cargo check --workspace --all-targets` — passed.
- `cargo test --manifest-path ai/Cargo.toml --lib --test ai_host_proof --test ai_session` — passed: 788 lib tests, 5 `ai_host_proof`, 12 `ai_session`; 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --test cli_ask --test cli_model --test cli_command --test cli_pipes --test cli_delegate` — passed: `gev` bin 327 passed/3 ignored, `cli_ask` 44, `cli_model` 6, `cli_command` 12, `cli_pipes` 69, `cli_delegate` 26; 0 failed.
- `cargo test --manifest-path tui/Cargo.toml --lib --test ai_a7a` — passed: 715 lib tests and 5 `ai_a7a` tests; 0 failed.
- `git diff --check` — clean.

## Left over

One initial full CLI bin run had a transient `a8e_model_add_stored_provider_completes_and_answers` credential-resolution assertion failure; it passed when rerun alone and in the final full bin run, so it was not reproducible. No release build, comprehensive cross-platform verification or CI monitoring was performed, per scope. The task record was archived before the closing commit.

## Original prompt


Follow Flowork. Continue the unfinished configuration unification task in the Gev repository.

Repository: `C:\Users\ncode\scripts\gev`
Branch: `feat/daemon-jobs`
Baseline HEAD: `f9f51bd8254c9150212f5b9c620f97cc4e0cc2a3`

The working tree contains uncommitted changes from an interrupted implementation. No commits were created.

Existing task record:
`tasks/current/fix-default-profile-prompt-1231-2206.md`

**Final objective**

Unify default and named profile configuration. Retire the legacy `ai.toml` profile-resolution path.

The default profile must be an ordinary profile whose only distinction is automatic selection when no profile is specified.

**Before implementation**

- Inspect the existing working-tree diff and task record.
- Identify completed, incomplete and redundant changes.
- Reuse valid existing work rather than reimplementing it.
- Consolidate the existing task record around the final objective.

**Required behavior**

- All profiles use the same loading, validation, resolution, editing and runtime application logic.
- Migrate legacy profile settings into `profiles/default.toml` without losing or silently overwriting user settings.
- Retain genuinely global settings separately where necessary.
- Remove obsolete default-profile branches and legacy resolution machinery.
- Default and named profiles follow identical system prompt composition rules.
- Preserve host-specific instructions and command-generation behavior.
- Configuration display, editing and outbound requests agree.
- Apply consistent behavior across CLI, daemon and editor.

Prefer removing redundant machinery over adding compatibility layers. Migration must be non-destructive and idempotent.

**Verification**

Check compilation first, since the previous implementation was interrupted.

Add targeted tests for migration, configuration resolution, editing and actual outbound payloads. Run affected local suites once. Investigate failures where necessary.

No comprehensive cross-platform verification, release builds or CI monitoring.

**Boundaries**

- Work exclusively in the Gev repository.
- Do not modify Gevh.
- Do not discard existing changes indiscriminately.
- Do not modify unrelated documentation.
- Do not terminate unrelated running processes.
- Complete the existing task record rather than creating another overlapping task.

Commit and push the completed implementation. Report the final configuration architecture, migration behavior, removed legacy paths and remaining dependencies on `ai.toml`.
