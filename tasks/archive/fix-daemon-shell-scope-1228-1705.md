Agent: Pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-28T17:05:48+08:00
End time: 2026-12-28T17:11:45+08:00

- Outcome: Daemon now resolves and attaches the shell scope from the client's forwarded environment before the first provider request, retained sessions keep it, unresolved scopes advertise no guessed dialect, and full Windows `cli_pipes` passes; committed and pushed, full CI dispatched and queued.

## Requirements checklist

- [x] Reproduce the daemon/embedded shell-dialect mismatch baseline on Windows.
- [x] Daemon resolves and attaches the shell scope before the first provider request, using the client's forwarded environment, matching embedded resolution.
- [x] Retained daemon sessions keep the attached scope.
- [x] If scope resolution fails, match embedded behavior and do not advertise a guessed shell.
- [x] Do not normalize the shell dialect in tests.
- [x] Run full `cli_pipes` target on Windows with `--no-fail-fast`.
- [x] Commit, push, and run full CI.

## What changed

- `cli/src/prepare/shell_scope.rs`: factored the provider credential-name check into shared `credential_names(ai_path, state_path, config)` used by both embedded `prepare` and the daemon; made the unsupported-platform `pin` stub crate-visible.
- `cli/src/daemon.rs`: for new daemon sessions with SHELL enabled, resolve the shell scope before `Driver` construction from the client's forwarded environment (falling back to the daemon process environment only when no snapshot was sent) via the shared `shell_scope::credential_names` + `shell_scope::pin`, then attach it with `driver.attach_exec_scope` before the first provider request. Credential-name check failures refuse before dispatch like embedded; pin failures leave the scope absent. Retained sessions skip resolution and keep their existing attached scope.
- `ai/src/session/native.rs`: removed the platform-default dialect guess (`bash`/`powershell7`) when no scope is attached; the tool declaration now names `unavailable` while preserving the advertised shell tool so resolution failures still surface as tool errors like embedded.
- `cli/tests/cli_pipes.rs`: added `daemon_shell_resolution_failure_matches_embedded_without_a_guessed_dialect` (embedded/daemon bodies equal under stripped shell-discovery env, no guessed dialect) and `daemon_retained_session_keeps_its_resolved_shell_scope` (daemon process has no shell; create resolves client forwarded env, resume with stripped env keeps identical tool declaration). Added `DaemonChild::start_without_env` helper and shared stripped-env runner; existing equivalence tests keep strict dialect equality without normalization.

## How

The daemon host now mirrors embedded pre-bind preparation: credential names are computed from the same ai.toml/state.toml/config inputs, the auto resolver runs against the client's forwarded environment snapshot, and the resulting `ExecScope` is attached to the new Session before driving. Because the Session retains that scope, a daemon-retained session keeps the same shell declaration and execution scope across resumes without re-resolving. When pinning fails, both hosts leave `exec_scope` absent; `build_outbound` no longer fabricates a platform dialect and advertises `unavailable` instead, while `prepare_native_execution` still resolves lazily or returns the existing tool-result resolution error.

## Verification

Baseline on Windows-native checkout at `cdf4d92`:
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_assembles_each_context_policy_like_embedded -- --exact --nocapture`: failed with embedded `Resolved shell: bash` vs daemon `Resolved shell: powershell7`.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_reuses_gev_with_identical_snapshot_requests_and_logs -- --exact --nocapture`: same `bash` vs `powershell7` mismatch.

After changes, Windows-native:
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes --no-fail-fast`: exit 0, **55 passed; 0 failed; 0 ignored** (includes the two previously failing tests and both new daemon scope tests).
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask production_shell_resolution_failure_surfaces_as_a_tool_error -- --exact`: passed (embedded resolution failure still advertises the tool and returns the resolution error as a tool result).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell_native missing_scope_defaults_cwd_and_resolves_shell_at_first_use -- --exact`: passed.
- `git diff --check`: clean.
- CI: implementation committed and pushed at `4f09e4fbe63c8167c01043f1ac323d79ccace0d3` on `feat/chat-live-display`; dispatched full `scope=full` workflow run [52263487096](https://github.com/black-ether/gev/actions/runs/52263487096), `status=queued` at submission, not polled; outcome unverified.

## Left over

- Full CI run 52263487096 outcome unverified (not polled per Flowork).

## Original prompt
Follow Flowork.
 Fix the daemon to resolve and attach the shell scope before the first provider request, the
 same way embedded does, using the client's forwarded environment. Retained sessions keep it.
 If resolution fails, match embedded behavior, and don't advertise a guessed shell. Don't
 normalize the dialect in tests. Run the full cli_pipes target on Windows with
 --no-fail-fast, commit, push and run full CI.
