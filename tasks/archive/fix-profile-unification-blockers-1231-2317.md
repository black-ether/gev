Agent: pi
Start time: 2026-12-31 23:17:28 +08:00
End time: 2026-12-31 23:32:52 +0800

- Outcome: Completed locally on feat/daemon-jobs. Fixed legacy-profile resurrection with a durable migration marker, moved shell default-on into the shared resolver/profile application, and aligned CLI/config UI default deletion surfaces.

## Requirements checklist

- [x] B1 Legacy resurrection: add durable migration completion/consumption so deleting/recreating or blanking `default`, clearing provider/model/prompt, conflicting legacy keys, and repeated loads cannot resurrect old legacy settings; existing explicit profile values win and no user settings are lost silently.
- [x] B1 tests: delete/recreate default stays blank; cleared provider/model/prompt stays cleared; conflict case; idempotent second load.
- [x] B2 Shell default-on: implement the default inside the shared resolver, remove host patches, keep editor session-only picks and `profile create --from` from freezing `shell=false` for profiles omitting shell, while honoring explicit `shell=false` everywhere.
- [x] B2 tests: both editor pick and `create --from` paths, including `--from default`.
- [x] B3 Default deletion surfaces agree: CLI `rm` warning is truthful for `default` (virtual empty resolves, asks continue); config UI allows deleting unassigned `default` like CLI.
- [x] Tests: add/update targeted tests and run affected Windows-native named suites once in quiet mode using `pp task --oneshot`; investigate failures.
- [x] Commit and push, no CI watch; complete and archive task record.

## What changed

`ai/src/profile.rs`: added the durable config-root marker `.profile-migration-v1`, written after the one-time migration completes (and skipped side-effect-free when no config/profile entries exist). Once present, `migrate_legacy_default_profile` is a no-op, so later loads cannot re-run migration and resurrect values after default deletion, recreation, blank creation, or field clearing. Existing explicit profile values still win; represented legacy keys are still removed, while conflicting `ai.toml` keys remain preserved and inert. Effective `capabilities.shell` default-on now lives in shared profile application (`apply_profile_limits`, used by `resolve_profile_config`, `apply_profile_overrides`, and `Profile::apply_limits`) instead of host patches. Added/updated migration and capability tests.

`tui/src/app/ai_panel/config.rs`, `tui/src/app/ai_panel/selectors.rs`: removed editor host-side shell default patches; resolution and session-only pick configs now inherit the shared profile resolver/application. Updated editor session-only-pick tests to assert omitted shell keeps shell-on and explicit `shell=false` stays off in session config and on the wire; updated rename-migration fixture to stage the profile selection explicitly.

`cli/src/prepare.rs`, `cli/src/profile_cmd.rs`: removed CLI shell default patch (only explicit invocation `--shell/--no-shell` overrides remain); `profile show` reads resolved capability; `profile create --from`/`--from-effective` capture the resolved shell-on value for omitted shell and preserve explicit `shell=false`. `profile rm default` now warns that deletion removes only the file and `default` remains the virtual empty profile, asks continue, and reports truthful post-removal assignment state. Added tests for `--from default`, explicit shell-off capture, and rm confirmation/truthfulness.

`cli/src/config_ui.rs`: default deletion confirmation now describes that only the file is removed and default remains virtual empty; test performs the actual unassigned default deletion and verifies fallback and single virtual default tab.

## How

B1 uses a durable marker rather than consuming/mutating legacy state: the migration completes once, preserves explicit/conflicting user sources without silent loss, and all later loads short-circuit before reading legacy fields. `state.toml` stays untouched; conflicting `ai.toml` profile keys remain present but cannot resurrect after the marker exists. The marker lives beside `ai.toml`/`state.toml` so deleting or recreating the `default` profile file cannot remove it; if no config/profile entries exist at all, migration returns without writing anything.

B2 centralizes the effective shell rule in shared profile application: an omitted `capabilities.shell` resolves enabled (`shell_explicit=false`), while an explicit `shell=false` always resolves disabled. Every resolver path and host rebuilding a config through `Profile::apply_limits` gets the same behavior; host-specific patches are gone. Capture paths construct captured profiles from resolved configs, so omitted shell captures `shell=true` while explicit off captures `shell=false`.

B3 keeps `default` as the virtual empty profile when its file is deleted. CLI asks consent with a truthful warning and adjusts the post-removal assignment note for default (other profiles keep the dangling-assignment refusal note). Config UI permits unassigned default deletion and states/verifies the virtual-empty result.

## Verification

All final suites were Windows-native, quiet, run with `pp task --quiet --oneshot`, and passed at the final revision. `cargo check --workspace --all-targets` and `git diff --check` were also clean.

- `ai`: `--lib --test ai_host_proof --test ai_session` — 790 lib passed, 5 `ai_host_proof`, 12 `ai_session`; 0 failed.
- `cli`: `--bin gev --test cli_ask --test cli_model --test cli_command --test cli_pipes --test cli_delegate` — bin 330 passed/3 ignored, `cli_ask` 44, `cli_model` 6, `cli_command` 12, `cli_pipes` 69, `cli_delegate` 26; 0 failed.
- `tui`: `--lib --test ai_a7a` — 716 lib passed, 5 `ai_a7a`; 0 failed.

Initial regression/full runs exposed test expectations that needed updating for the new semantics (old shell-false equivalence test, migration marker guard for nonexistent roots, and the rename fixture staging profile selection); all were fixed. Two cli_pipes recording assertions failed only during a concurrent three-suite run under load; each passed alone and the complete final CLI run passed.

## Left over

No release build, cross-platform verification or CI monitoring was performed, per scope. No code docs outside the task record were modified. Remaining uncommitted changes: none after the closing commit.

## Original prompt


Follow Flowork. Fix config unification blockers at 7752020 on feat/daemon-jobs.

B1 Legacy resurrection: migrate_legacy_default_profile runs every load, legacy state pick never consumed, conflicting ai.toml keys kept. Delete/recreate default, blank create, or clearing provider/model/prompt is undone next load. Fix with durable migration-done marker and/or consuming legacy state pick + root keys once represented or explicitly cleared. Cleared settings must stay cleared; explicit profile values still win; no user settings lost silently. Tests: delete/recreate default stays blank, clear provider/model/prompt stays cleared, conflict case, idempotent second load.

B2 Shell default-on: apply inside shared resolver, remove host patches. Editor session-only pick and profile create --from must not freeze shell=false for profiles omitting shell; explicit shell=false still honoured everywhere. Tests both paths incl --from default.

B3 Default deletion surfaces agree: CLI rm warning truthful for default (virtual empty resolves, asks continue), config UI allows deleting unassigned default like CLI.

Windows-native named suites once, quiet mode, pp task --oneshot for tests. Commit push, no CI watch. Report verified.
