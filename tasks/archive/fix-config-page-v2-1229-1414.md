Agent: pi
Start time: 2026-12-29 14:14 +08:00
End time: 2026-12-29 14:30 +08:00

- Outcome: Five config page v2 fixes implemented and verified; committed and pushed to feat/config-page-v2.

## Requirements checklist

- [x] B1. Below minimum size (24x10), ignore all input except quit; regression test sub-minimum double-click delete and non-quit keys do nothing.
- [x] B2. Mouse tab click assigns only when switch succeeds; switch failure surfaces error and leaves assignment untouched; test both paths.
- [x] B3. Scroll or truncate tab row so viewed profile, assigned (*) profile, and [+] are always visible and clickable, preserving styling.
- [x] B4. Scope resolution filters with the pinned profile's shell_env_allow instead of current config; test pin under A, switch config to B before first shell call, first shell scope still uses A.
- [x] B5. Default profile reads/writes provider, model, system_prompt_extra, context_policy in ai.toml root with source global and no no-effect warning; named profiles keep profiles/<name>.toml; unset default removes root key; gev config list/set/unset same routing; never create profiles/default.toml and leave existing one alone.
- [x] B5 label: system_prompt_extra page label is "System prompt" (already in the shared registry at 0d48304); file/CLI/JSON key remains system_prompt_extra, with a page test pinning both.
- [x] Windows-native verification: full cargo test per affected package (ai, cli, tui) once with exit codes.
- [x] Flowork record in tasks/current/ moved to tasks/archive/ when done; push to feat/config-page-v2; do not consolidate.

## What changed

- `cli/src/config_ui.rs`
  - Added a render-tracked sub-minimum size gate: keyboard input below 24x10 is ignored except Esc/Ctrl-C quit; mouse click/scroll input is ignored in `on_mouse_input`/`mouse_click` below that size.
  - Mouse tab clicks now call `assign_cli_profile` only when `switch_profile` succeeds; a failed switch leaves profile and assignment untouched and keeps the surfaced error.
  - Replaced left-to-right clipping tab hits with a rendered-tab layout that keeps the viewed tab, the assigned `*` tab, and `[+]` visible and hittable; it reserves room for `[+]`, truncates long tab names while preserving `[`/`*`/` x]`, keeps full labels when all fit, and keeps existing focus/assigned/idle styling.
  - Removed the default-profile no-effect warning plumbing (`warning_y`, `editor_warning`, `mode_warning`).
  - Added regression tests for B1/B2/B3 and updated default-profile page tests for root routing, no warning, and the "System prompt" label.
- `ai/src/settings.rs`
  - Removed `default_profile_warning_for_key` / `SettingState::default_profile_warning`.
  - Default-profile `state()` ignores the four legacy fields in a legacy `profiles/default.toml`, reads their values from `ai.toml` root keys when present with `Source::Global`, and otherwise falls back to profile defaults.
  - `SettingsStore::set`/`reset` route `provider`, `model`, `system_prompt_extra`, `context_policy` for `default` to `ai.toml` root scalars (unset removes the key); named profiles still use `profiles/<name>.toml`; `profiles/default.toml` is never created or edited by those routes.
  - Added settings tests for root routing, default resolution pickup, flat-provider model routing, unset removal, old default.toml preservation, and named-profile isolation.
- `cli/src/config_cmd.rs`
  - Removed list/set default-profile warnings; `config set` reports `(global)` when the resulting state source is global (so default-routed keys report global).
  - Added CLI routing test for all four keys, unset, old default.toml preservation, and named-profile writes.
- `cli/tests/cli_model.rs`
  - Updated the config integration test to assert root routing, global sources, no warnings, root unset, no default.toml creation, and old default.toml preservation.
- `ai/src/session/native.rs`
  - `resolve_default_scope` now filters with the session's pinned `shell_env_allow` (falling back to turn config only when no allowlist was pinned), so a config switch before first shell execution keeps the first profile's rules.
  - Added regression test pinning under A, switching config to B, and asserting first scope uses A's allowlist.

## How

- Re-ran the new regression tests against the unmodified 0d48304 behavior first: B1 double-click deleted `work.toml`; B2 switched-star/assignment failure test failed; B3 overflow hit test could not find `Tab`/`[+]`; B4 first scope contained B's token instead of A's; B5 default provider source was Default instead of Global. Baseline CLI `se3_embedded` interrupt test was also run at stashed 0d48304 and failed identically.
- Implemented the gates, click ordering, tab layout/truncation, pinned allowlist read, and default-root routing as described above, then ran the targeted tests and full per-package suites.

## Verification

Windows-native only; no WSL/Linux runs.

- Targeted post-cleanup check: `cargo test --manifest-path cli/Cargo.toml --bin gev config_ui::tests` — exit 0 (30 passed, 0 failed).
- `cargo test --manifest-path ai/Cargo.toml` — runner exit 0. All targets passed: lib 781 passed; ai_client 13; ai_host_proof 5; ai_native_wire 21; ai_real_provider 2; ai_session 11; ai_stored 3; c1_downgrade_gate 1; context_segments 61; se1_collector_memory 1; se1_collector_perf 0 passed/1 ignored; se1_embedded_log 6; se1_shell_collector 8; se1_shell_collector_native 5; se1_shell_context_bound 6; se1_shell_custody 5; se1_shell_events 3; se1_shell_file_tracking 6; se1_shell_foundation 15; se1_shell_limits 9; se1_shell_logger_attachment 5; se1_shell_native 7; se1_shell_parallel 10; se1_shell_parallel_spool 4; se1_shell_raw_output 5; se1_shell_recording 2; se1_shell_turn_summary 2; se1_shell_windows 2; platform-gated se2a1_unix/probes/reclamation, se2a2_unix, se2a3_unix, se2h2_unix, se2h3a_macos_probes, se2h3b_linux/macos 0 passed; se2b3_windows 5; se3_a_admission 4; doc-tests 0.
- `cargo test --manifest-path cli/Cargo.toml` — runner exit 101. All targets passed except the pre-existing `se3_embedded` failure: bin gev 304 passed/3 ignored; cli_ask 40; cli_command 11; cli_delegate 26; cli_model 6; cli_pipes 54; cli_recovery 1; cli_setup 3; se3_embedded 77 passed, 1 failed (`interrupt_guard_restores_the_previous_handler`, watchdog timeout waiting for Ctrl-C restoration). The same test fails identically on unmodified 0d48304 (stashed-worktree check exit 101), so it is environmental/pre-existing and not caused by this change.
- `cargo test --manifest-path tui/Cargo.toml` — runner exit 0. All targets passed: lib 715 passed; bin gev_editor 7; ai_a7a 5; golden 2; highlight 9; state_cli 2; doc-tests 0.
- `git diff --check` passed.

## Left over

- Pre-existing Windows environment failure in `cli/tests/se3_embedded.rs::interrupt_guard_restores_the_previous_handler` remains; it is reproducible at baseline 0d48304 and untouched by this task.
- No CI dispatch/polling performed (dispatched separately per instruction).
- No docs updated beyond the task record.

## Original prompt


config page v2 fix round (Hana NOT-YET at 0d48304 + one Jojo addition)
Work on branch feat/config-page-v2 at 0d48304. Five fixes, nothing else. The
v2 design decisions stand as implemented (TV-guide preview/assign, * marker,
delete pop-up, filter group headers, no footer legend, detected inline) — do
not revisit them.
B1. Gate input below minimum size
Render guards below 24×10 but key/mouse dispatch has no size gate. At 80×6 the
delete popup's Yes overlaps the x on [work x]: double-clicking that x opens
ConfirmDelete, then clicks the invisible Yes — profile deleted while the screen
shows only "terminal too small". Assign/create/edit are likewise blind.
Fix: below minimum size, ignore all input except quit. Test: at a sub-minimum
size, the double-click sequence above deletes nothing; keys other than quit do
nothing.
B2. Mouse tab click assigns only on switch success
Tab click calls switch_profile then unconditionally assigns. If the switch
fails but assign succeeds, * moves while the page still views/edits the old
profile and the assign success clears the switch error — wrong-profile writes,
no signal.
Fix: assign only when the switch succeeded; on switch failure, surface the
error and leave assignment untouched. Test both paths.
B3. Profile tabs overflow
At narrow widths later tabs, their x, and [+] are unreachable; the viewed
or assigned profile may be off-screen. Keyboard preview works blind; mouse
assign/delete/create for overflowed profiles is impossible.
Fix: scroll or truncate the tab row so the viewed profile, the assigned (*)
profile, and [+] are always visible and clickable. Keep the current styling.
B4. Scope resolution must use the pinned allowlist
set_config pins the first config's shell_env_allow and state persists it,
but resolve_default_scope filters with turn_config.shell_env_allow; the
scope caches only after the first shell execution. Switch profile before any
shell call and the new profile's rules apply, contradicting the resume-stable
claim. Embedded/daemon resume paths mask it via config overwrite; an
editor-panel-style config switch does not.
Fix: scope resolution filters with the pinned allowlist. Test: pin under
profile A, switch config to profile B before any shell call, first shell scope
still uses A's allowlist.
B5. Four legacy fields write ai.toml root under the default tab (Jojo)
provider, model, system_prompt_extra and context_policy are
profile-scoped in the settings registry, so editing them under the default tab
materialises profiles/default.toml — a file default-profile resolution
ignores. The page currently warns they have no effect there. Jojo's ruling:
route them properly instead of warning.
Fix: when the viewed profile is the built-in default, those four settings read
and write the ai.toml root keys (that is where default resolution reads
them), show source global, and drop the no-effect warning. Under a named
profile they keep writing profiles/<name>.toml as now. Unset under default
removes the root key. gev config list/set/unset follow the same routing for
the default profile. Never create profiles/default.toml; if one exists from
the old behaviour, leave it alone.
Also rename the page label for system_prompt_extra to "System prompt" — on
the CLI it is the profile's whole system prompt (the built-in CLI prompt is
blank), so "extra" undersells it. Display label only: the file key stays
system_prompt_extra everywhere (ai.toml, profile files, gev config
keys/JSON), so nothing on disk changes.
Test: set system_prompt_extra under default → lands in ai.toml root, no
profiles/default.toml created, default resolution picks it up; same for one
of provider/model; named-profile behaviour unchanged; page renders the
"System prompt" label while the stored key remains system_prompt_extra.
Verification
Windows-native only, no WSL/Linux runs. Run every test target of the affected
packages once (cargo test per package — ai, cli, tui — not a named subset;
a named subset hid a red cli_ask target for a whole branch once). Report
per-package results with the runner's own exit codes. Flowork record in
tasks/current/, moved to tasks/archive/ when done. Push to
feat/config-page-v2; do not consolidate — CI and re-evaluation are dispatched
separately. follow flowork
