Agent: Pi
Start time: 2026-12-25 20:54:29 +0800
End time: 2026-12-25 21:24:49 +0800

- Outcome: done — configuration/dispatch reshape landed on `feat/gev-reshape`; no blockers.

## Requirements checklist

- [x] Remove prepared-configuration comparison, capability freshness comparison and stale-preparation refusal, including daemon dispatch-time recheck, embedded driver per-send freshness callback and shell preparation freshness snapshot call.
- [x] Keep configuration resolution (daemon at dispatch, CLI at startup); remove comparison against earlier snapshot and refusal on difference.
- [x] Configuration changes apply to next applicable operation; running operation keeps starting configuration.
- [x] Replace provider-selection blocked state with ordinary configuration errors; never silently substitute another provider.
- [x] Allow provider/model switching during active session; attempt next request and return provider's actual error if incompatible; warn once non-blocking when effective provider changes mid-session.
- [x] Keep parse-time structural validation unchanged; remove only dispatch-time vetoes.
- [x] Preserve provider-specific wire formatting exactly (including Groq `channel` exclusion).
- [x] Leave execution input validation and redaction unchanged.
- [x] Remove tests covering freshness refusals and blocked state; keep/update surviving tests; add daemon/embedded changed-config-proceeds and mid-session switch/warn-once tests.
- [x] Run targeted regression tests and local smoke test; record blockers instead of reintroducing refusals.
- [x] Commit and push `feat/gev-reshape`.

## What changed

- `ai/src/client/config.rs`: deleted `FreshnessChange`, `freshness_change`, `AiConfig.selection_block`, `blocked_config`; `AiProviders::resolve`/`resolve_for_use` now return `Result<AiConfig, String>` and blocked/auth-rejected selections are ordinary configuration errors (no substitute provider).
- `ai/src/profile.rs`: profile resolution and overrides propagate resolution errors instead of returning blocked stand-ins.
- `ai/src/session.rs`, `ai/src/session/native.rs`: removed `ReplayRoute`/route pinning and provider/model/endpoint replay refusal so the next request is attempted against newly selected provider/model; deleted `Refusal::SelectedProviderRejected` and selection-block send check; added one-shot non-blocking mid-session provider-change notice (`Outcome::Notice`) and `clear_config`.
- `cli/src/prepare.rs`, `cli/src/prepare/shell_scope.rs`: deleted `FreshnessError`, freshness-snapshot/comparison helpers and `freshness_change_text`; shell preparation still collects checked credential-exclusion names for redaction but performs no freshness resolution/comparison; preparation uses fallible resolution errors.
- `cli/src/embedded.rs`, `cli/src/session_driver.rs`, `cli/src/ask.rs`, `cli/src/command.rs`: removed per-send freshness callbacks from `drive_embedded`/`drive_shell`/`run_one_shot` and pre-dispatch freshness checks from ask/command paths; `Output` prints emitted notices immediately while avoiding duplicate finish notices.
- `cli/src/daemon.rs`: removed dispatch-time `recheck_fresh` and stale-preparation branch; daemon still resolves current configuration at dispatch and refuses only ordinary resolution errors.
- `cli/src/model_cmd.rs`, `cli/src/model_picker.rs`, `cli/src/profile_cmd.rs`: removed blocked-config UI/stand-in branches and provider-row blocked marker; resolution errors use ordinary error reporting.
- `tui/src/app/ai_panel/config.rs`, `conversation.rs`, `ai_panel.rs`, `providers.rs`, `selectors.rs`: replaced freshness gate with pre-send current-config resolution/adoption (no comparison/refusal on difference); replaced blocked state with `config_error`/cleared session config; provider/model switches update config and next send resolves current config; pending named-profile pick remains session-only.
- Tests: removed freshness-refusal and blocked-state tests; updated surviving expectations; added embedded changed-config-proceeds coverage, daemon retained-session current-config/provider-switch warning-once integration smoke, and TUI mid-session provider switch/provider-error/warn-once coverage. Owner-added R1 prompt in `tasks/archive/feat-reshape-r1-capability-availability-1225-2020.md` preserved verbatim and included.

## How

- Kept existing host resolution points (CLI startup, daemon dispatch, TUI pre-send/panel operations) but deleted every comparison against earlier snapshots and every stale-preparation refusal.
- Made blocked selection resolve as `Err` at the shared engine boundary so CLI, daemon, profile/model commands and editor all surface the same ordinary configuration error path; no config is installed when resolution fails.
- Session keeps the turn-start config snapshot for active turns; next send uses whichever config the host installed/resolved. Removed replay-route pinning so provider/model switches go to the new provider and its actual transport error (if any) surfaces normally.
- Provider-change warning is queued on commit of the first turn under a different provider than the previous committed turn, emitted on the next poll before stream outcomes, never refuses/delays dispatch, and resets with conversation reset.

## Verification

- `cargo check --manifest-path ai/Cargo.toml --all-targets`, `cli/Cargo.toml --all-targets`, `tui/Cargo.toml --all-targets`: passed (pre-existing dead-code/unused warnings only; production call sites clean).
- AI targeted Windows: `ai_client` 13, `ai_session` 11, `ai_host_proof` 5, `ai_stored` 3, `ai_native_wire` 21, `se1_shell` 72 passed (includes updated provider/model switch dispatch). Full ai lib: 678 passed; 3 unrelated `launch::windows::console_probe_tests` failed in this environment with Windows path-too-long error 206.
- CLI targeted Windows: bin `gev` 186 passed, 3 ignored; `cli_ask` 27 passed (includes conflicting-profile agent smoke from R1 and updated config tests); `cli_command` 11; `cli_delegate` 26; `cli_pipes` 51 passed including real-binary daemon `daemon_current_config_change_and_provider_switch_warn_once`; `cli_model` 4; `cli_setup` 1; `cli_recovery` 3 passed. `se3_embedded`: 23 passed, 1 pre-existing Windows non-interactive `interrupt_guard_restores_the_previous_handler` failure (same baseline limitation as R1).
- TUI targeted Windows: lib 715 passed including `mid_session_provider_switch_attempts_new_provider_and_warns_once`, `a8d_send_applies_a_changed_configuration_at_the_next_operation`, `se1_f_editor_profile_capability_edit_applies_at_next_send`; `ai_a7a` 5 and `state_cli` 2 passed.
- Native Debian WSL temporary worktree on R1 (`d4c477f`) with R2 diff: `ai se1_shell` 70 passed; `cli_ask` 27 passed; `cli_pipes daemon_current_config_change_and_provider_switch_warn_once` 1 passed; `tui --lib` new provider-switch test 1 passed. Worktree removed; WSL checkout untouched.
- Local smoke: real CLI binary daemon retained session under Alpha, external config switch to Beta, next request reached Beta, provider error was returned on incompatible turn, and warning appeared once; embedded CLI changed-config test dispatched prepared operation; TUI switch test verified attempt/error/warning-once.
- `git diff --check`: clean.

## Left over

- Execution input validation and redaction remain for later reshape parts (credential exclusion behavior preserved).
- Known pre-existing Windows environment failures remain unrelated: `se3_embedded::interrupt_guard_restores_the_previous_handler` and 3 `ai` console-probe path-length tests.
- No blockers; WSL scratch removed.

## Original prompt
# GEV Reshape — R2: Configuration and dispatch

Continue on `feat/gev-reshape` (R1 landed as `d4c477f`). Add R2 as
a new commit on the same branch.

Goal: configuration is read when it is loaded and used as it
stands when an operation runs. Nothing re-checks a prepared
configuration against the current one at dispatch time, and no
send is refused because the configuration changed or no longer
matches what was prepared.

## Changes

- Remove the prepared-configuration comparison, the capability
  freshness comparison, and the stale-preparation refusal —
  including the daemon's dispatch-time recheck, the per-send
  freshness callback in the embedded driver, and the freshness
  snapshot call in the shell preparation path.
- Configuration resolution itself stays: the daemon still
  resolves the current configuration at dispatch; the CLI still
  resolves at startup. What goes is comparing that resolution
  against an earlier snapshot and refusing on any difference.
- Configuration changes apply to the next applicable operation.
  An operation already running keeps the configuration it
  started with.
- Replace the provider-selection blocked state with ordinary
  configuration errors (the same error surface as any other
  invalid configuration). Never substitute a different provider
  silently.
- Provider and model switching is allowed during an active
  session. The next request is attempted against the newly
  selected provider/model; if it is incompatible, the provider's
  actual error is returned. When the effective provider changes
  mid-session, warn the user once, non-blocking: the session
  history was built under a different provider. The warning
  never refuses or delays the send.
- Parse-time structural validation is unchanged: a profile that
  names a model must name its provider, and invalid profiles
  still fail when loaded. Only dispatch-time vetoes are removed.
- Provider-specific wire formatting is preserved exactly
  (including the Groq `channel` exclusion).

This prompt covers R2 only — execution input validation and
redaction are separate later parts; leave them as they are.

## Working rules

Prefer deletion over replacement; do not add abstractions to
reorganise what remains. Remove tests that covered freshness
refusals and the blocked state; keep or update tests for
surviving behaviour. Add coverage for: a configuration changed
between preparation and dispatch proceeds with the current
configuration (test this on the daemon route as well as
embedded); a mid-session provider switch is attempted and the
warning is shown once. Run the targeted regression tests and a
local smoke test. If something blocks a removal, record the
blocker — do not reintroduce a removed refusal under a
different name.

Commit and push `feat/gev-reshape`. Report: mechanisms removed,
observable behaviour changes, verification results, production
code added/removed, final commit.