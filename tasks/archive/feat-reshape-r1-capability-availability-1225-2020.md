Agent: Pi
Start time: 2026-12-25 20:20:19 +0800
End time: 2026-12-25 20:40:30 +0800

- Outcome: done — capability availability reshaped on `feat/gev-reshape`; no blockers.

## Requirements checklist

- [x] Explicit `-a` overrides any profile capability setting that would disable shell; the profile may hold a default but may not veto explicit `-a`.
- [x] Editor sessions default to shell mode enabled.
- [x] Remove runtime host enablement gates (per-platform opt-in conditions on SHELL advertisement).
- [x] Remove scope pinning as an eligibility requirement; cwd defaults to the process invocation directory at session start, shell executable resolves via PATH/platform default at first use, resolution failures surface as tool errors.
- [x] Decouple terminal reader release, terminal restoration verification and Linux Secret Service condition from shell availability.
- [x] Preserve direct-command routing: prompts classified as direct CLI commands still do not advertise SHELL.
- [x] Leave configuration freshness, execution input validation and redaction unchanged.
- [x] Run targeted regression tests and local smoke test (agent session with conflicting profile advertises SHELL and executes a real command).
- [x] Commit coherent change set and push `feat/gev-reshape`.

## What changed

- `ai/src/session.rs`: SHELL advertisement now depends only on effective `capabilities.shell` and excludes `HostPromptKind::CliCommand`; removed executor/scope-absolute gates. Session records its process invocation cwd at construction. Cancellation keeps partial text when no native tool batch is pending (preserves editor partial-answer behavior under default tool advertisement).
- `ai/src/session/native.rs`: the tool declaration is always emitted when advertised, using the session-start cwd and a platform-default dialect until a scope resolves. First execution without a host-attached scope resolves cwd from session start and shell/env via PATH/platform default, caches the resolved scope, and returns resolution failures as tool-result refusals.
- `cli/src/prepare/shell_scope.rs`: removed `launch_eligibility` (platform opt-in, terminal reader release, terminal restoration verification, Linux Secret Service gates). Scope pinning is best-effort; pin failure yields `Enabled(None)` so SHELL still advertises and first-use resolution decides execution. Provider-definition freshness failure remains a pre-dispatch freshness error.
- `cli/src/prepare.rs`: dropped terminal/keyring shell-eligibility bookkeeping and the `Ineligible` dispatch branch; disabled capability still routes plain.
- `cli/src/embedded.rs`: one-shot shell path no longer drops scope on interrupt-install failure and no longer prints a pre-decision unavailable diagnostic; executor owner is constructed whenever shell mode is enabled, with optional attached scope.
- `cli/src/main.rs`: removed stale help sentence claiming ineligible invocations report execution unavailability.
- `cli/src/prompt.rs`: kept terminal reader/restoration state for its own feature, marked the now-unconsumed trait accessor.
- `tui/src/app/ai_panel/config.rs`, `tui/src/app/ai_panel/selectors.rs`: built-in editor default-profile resolution enables shell capability (named profiles retain their configured capability).
- Tests updated/added: removed launch-gate tests; updated tool-free/advertised expectations; added CLI regression for `-a --profile` with `shell = false` executing a real command, CLI resolution-failure tool error, editor default-profile SHELL advertisement, and Session missing-scope first-use defaults.

## How

- Kept existing `ExecScope` when a host successfully pins one (preserving environment filtering and credential exclusions), but made it optional for eligibility and execution. Unpinned sessions resolve defaults on first tool use.
- Treated missing executor/resolution environment failures through the existing native batch refusal path (`ExecutionRefused` -> correlated tool result), never by hiding the tool.
- Kept freshness comparison/gate and credential-name checking behavior except that the provider-definition name-check failure now surfaces as a freshness refusal before dispatch rather than hiding SHELL behind an ineligible route.

## Verification

Windows checkout at this working tree:

- `cargo test --manifest-path ai/Cargo.toml --test se1_shell --quiet`: 72 passed. Also `ai_native_wire` 21, `ai_session` 11, `ai_host_proof` 5, `ai_client` 13 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --quiet`: 27 passed, including `production_agent_flag_overrides_a_profile_disabling_shell` real smoke (marker command executed, request advertises `shell`) and `production_shell_resolution_failure_surfaces_as_a_tool_error` (advertised, resolution failure returned as tool result).
- `cargo test --manifest-path cli/Cargo.toml --test cli_command --test cli_delegate --test cli_pipes --no-fail-fast`: 11 + 26 + 50 passed.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --quiet`: 197 passed, 3 ignored.
- `cargo test --manifest-path tui/Cargo.toml --lib --no-fail-fast`: 718 passed, including new `editor_default_profile_advertises_shell` and updated `editor_shell_capability_without_executor_advertises_shell`.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded --no-fail-fast`: 23 passed, 1 pre-existing Windows non-interactive limitation `interrupt_guard_restores_the_previous_handler` failed (same documented environment limitation as baseline task records).

Native Debian WSL checkout (temporary worktree on f0a259f + this diff, ext4 target):

- `cargo test --manifest-path ai/Cargo.toml --test se1_shell --quiet`: 70 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --quiet`: 27 passed (includes conflicting-profile agent smoke and first-use resolution failure tool error).
- `git diff --check`: clean.

## Left over

- Configuration freshness, execution input validation and redaction were left for later reshape parts.
- The pre-existing Windows `se3_embedded::interrupt_guard_restores_the_previous_handler` environment failure remains unrelated (baseline limitation).
- WSL scratch worktree removed; WSL checkout left untouched with its pre-existing files.

## Original prompt
# GEV Reshape — R1: Capability availability

Fetch origin and create `feat/gev-reshape` from `f0a259f` on
`feat/agent-cli-usability`. Do not modify the original branch.

Goal: when agent mode is on, the native SHELL tool is advertised.
Nothing in the harness decides in advance whether shell execution
is allowed to work; if something is wrong with the environment,
the failure surfaces as a tool error when the model calls SHELL.

## Changes

- Explicit `-a` overrides any profile capability setting that
  would disable shell. The profile may hold a default; it may not
  veto an explicit `-a`.
- Editor sessions default to shell mode enabled.
- Remove runtime host enablement gates (per-platform opt-in
  conditions on SHELL advertisement).
- Remove scope pinning as an eligibility requirement. Replacement
  behaviour: the working directory defaults to the process
  invocation directory at session start; the shell executable is
  resolved via PATH / platform default at first use. Resolution
  failures are tool errors, not a missing tool.
- Decouple terminal reader release, terminal restoration
  verification, and the Linux Secret Service condition from shell
  availability. They may still gate their own features; they no
  longer gate SHELL.
- Preserve direct-command routing: prompts classified as direct
  CLI commands still do not advertise SHELL.

This prompt covers R1 only — configuration freshness, execution
input validation and redaction are separate later parts; leave
them as they are.

## Working rules

Prefer deletion over replacement; do not add abstractions to
reorganise what remains. Remove tests that covered removed
gates; keep or update tests for surviving behaviour. Run the
targeted regression tests and a local smoke test (agent session
with a conflicting profile must advertise SHELL and execute a
real command). If something blocks a removal, record the blocker
— do not reintroduce a removed restriction under a different
name.

Commit the coherent change set and push `feat/gev-reshape`.
Report: mechanisms removed, observable behaviour changes,
verification results, production code added/removed, final commit.