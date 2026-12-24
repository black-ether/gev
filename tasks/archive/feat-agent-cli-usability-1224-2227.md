# feat — CLI usability correction

## Report

- Outcome: **done** — focused CLI usability correction implemented, locally verified on native Windows and Debian WSL, and stopped for independent evaluation. No merge, CI polling or gevh/daemon-protocol change.
- What changed:
  - Added `-a` / `--agent` as a one-invocation SHELL override for ordinary embedded asks. It inherits the effective provider, model, credentials, NEED and other configuration, preserves profile-based SHELL activation, leaves SHELL off by default, applies in both prepare and freshness resolution, preserves automatic recording, and rejects `-c`, `--backend daemon`, `--session` and `--detach` explicitly. No profile or state writes.
  - Restored the `gev: asking <provider> (<model>)…` announcement on the shell-aware embedded route. Removed routine dispatch-prepared and successful execution diagnostics (dispatch IDs, capture completeness, successful cleanup) from terminal output while preserving them in session recordings. Failures and incomplete cleanup stay visible; unresolved-custody reporting is unchanged.
  - Replaced the generic provider/turn diagnostic with actionable provider error details. Non-2xx errors preserve HTTP status and provider body details; SSE errors after HTTP 200 now preserve `HTTP 200` plus provider detail. Provider details are bounded, and session error notices are redacted/bounded through the existing `diagnostic_field` infrastructure. Nonblocking diagnostic delivery and logger redaction remain intact.
  - Empty and whitespace-only content responses fail with the `empty answer` diagnostic instead of committing a successful answer. Reasoning-channel content is never promoted, retried or executed; `-c` empty content keeps the named `the model returned no command` failure.
  - Updated CLI help, profile help/show output, and README examples to make `gev -a "task"` the primary documented autonomous invocation.
- How: Changes are in `ai/src/client/transport.rs`, `ai/src/session.rs`, `cli/src/main.rs`, `cli/src/prepare.rs`, `cli/src/command.rs`, `cli/src/ask.rs`, `cli/src/session_driver.rs`, `cli/src/embedded.rs`, `cli/src/embedded/diagnostics.rs`, `cli/src/profile_cmd.rs`, `README.md`, plus unit/integration tests in `ai/src/session.rs`, `ai/tests/ai_client.rs`, `cli/src/tests.rs`, `cli/src/profile_cmd.rs`, and `cli/tests/cli_ask.rs`. Implementation revision: `16fccd7`.
- Verification:
  - Production CLI controlled-fixture coverage (real `gev` binary, blocking loopback fixture): autonomous `-a` execution with no profile, default recording with and without a command, provider override inheritance with no state writes, all incompatible flag combinations, HTTP 400/HTTP 200 SSE/huge error handling with redaction and recording privacy, empty/whitespace/reasoning-only responses and command-generation empty failure, provider/model announcement, and routine terminal-output suppression. All 25 `cli_ask` tests pass on Windows and Linux.
  - Debian WSL (`16fccd7`, detached ext4 worktree): `cargo test --locked --manifest-path cli/Cargo.toml --all-targets --no-fail-fast` passed all targets (197 unit, 25 cli_ask, 13 cli_command, 27 cli_delegate, 4 cli_model, 69 cli_pipes, 1 cli_recovery, 3 cli_setup, 24 se3_embedded; 3 expected ignored). `cargo test --locked --manifest-path ai/Cargo.toml --all-targets --no-fail-fast` passed all targets (503 lib + all integration targets, including 14 ai_client, 16 ai_session, 52 se1_shell and all Unix native suites; 1 expected ignored).
  - Native Windows: all affected tests and `tui --all-targets` passed (744 library + 7 binary + 23 integration tests). `cli --all-targets` passed all targets except `se3_embedded::interrupt_guard_restores_the_previous_handler`, which fails in this non-interactive Windows shell because `GenerateConsoleCtrlEvent` does not reach the child (reproduced isolated; no related code changed; passes natively on Linux). `ai --all-targets` passed all runtime/transport/session/shell suites; the three `launch::windows::console_probe_tests` fail before execution because this shared Windows target's `rustc` fixture command line exceeds `CreateProcess`'s length limit (OS error 206), reproduced isolated and unrelated to the task; the same ai fixture compiles/passes on Linux.
  - No new dependencies; release binary size baseline not applicable.
- Left over: independent evaluation; cross-platform CI not dispatched or waited on. Linux `tui` target was not rerun because the change is platform-neutral in `gev-ai` and the full Windows `tui` target passed; Windows-only environmental failures above are recorded.

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-24 22:27:06 +0800
- Completed: 2026-12-24 22:53:01 +0800

## Original prompt

# Task: CLI usability correction

Follow Flowork.

SE3-C has been independently accepted. Start from the consolidated `shell-execution` branch and create `feat/agent-cli-usability`.

This task corrects the public CLI interface without changing the execution architecture.

## 1. Agent activation

Add `-a` / `--agent` as an invocation-level override enabling SHELL for ordinary embedded asks.

```text
gev "question"
gev -a "task"
gev -c "instruction"
gev -a --provider DeepSeek "task"
```

Requirements:

- No profile creation or modification required.
- Inherit the effective provider, model, credentials, NEED setting and other configuration.
- Preserve profile-based SHELL activation.
- SHELL remains disabled by default.
- Reject incompatible combinations explicitly.
- Integrate with existing capability freshness checks.
- Preserve automatic recording when effective SHELL is enabled.

## 2. Terminal output

Restore the existing provider/model announcement convention.

Remove routine internal execution diagnostics from normal terminal output, including dispatch IDs, capture completeness and successful custody cleanup.

Preserve those details in session recordings.

Actual failures, incomplete cleanup and unresolved custody must remain visible.

Do not implement the full progress renderer in this task.

## 3. Error reporting

Replace the generic diagnostic:

`gev: the provider request or turn reported a problem`

with actionable, bounded and redacted error information.

Preserve HTTP status and meaningful provider error details where available, including SSE errors returned after HTTP 200.

Reuse existing diagnostic infrastructure. Preserve nonblocking delivery and recording privacy guarantees.

## 4. Empty responses

Do not classify an empty content response without a valid actionable proposal as a successful answer.

Return an appropriate failure outcome and diagnostic.

Do not execute commands from reasoning, detect reasoning markers for retries, promote reasoning to content, or introduce additional orchestration.

## 5. Documentation

Update CLI help, profile help and relevant README examples.

Make `gev -a "task"` the primary documented way to invoke autonomous execution.

## Constraints

- No native tool-calling implementation yet.
- No SHELL grammar or prompt redesign.
- No new execution loop.
- No changes to host safety, custody or admission policy.
- No daemon protocol changes.
- No gevh changes.
- No unrelated refactoring.
- Preserve ordinary Q&A, NEED and command-generation behavior.

## Verification

Cover flag parsing, configuration precedence, freshness, incompatible combinations, recording defaults, error redaction, empty responses and terminal output.

Exercise the actual production CLI with a controlled provider fixture.

Run affected local regression tests and native Windows/Linux tests where relevant.

Archive the implementation record, commit and push. Stop for independent evaluation. Do not merge or wait for cross-platform CI.

Keep this a focused correction rather than another major implementation programme.

## Requirements checklist

- [x] `-a` / `--agent` invocation-level SHELL override for ordinary embedded asks; no profile mutation; inherits effective configuration; profile activation preserved; SHELL default off; explicit rejection of incompatible combinations; freshness integration; default recording preserved.
- [x] Restore provider/model announcement; remove routine internal execution diagnostics from terminal; keep details in recordings; failures/incomplete cleanup/unresolved custody stay visible.
- [x] Replace generic provider diagnostic with actionable, bounded, redacted error details; preserve HTTP status and provider/SSE error details; reuse diagnostic infrastructure; nonblocking delivery and recording privacy preserved.
- [x] Empty content response without actionable proposal is a failure with diagnostic; no reasoning execution/marker retry/promotion/orchestration.
- [x] Update CLI help, profile help, README examples; `gev -a "task"` primary autonomous invocation.
- [x] Verify flag parsing, precedence, freshness, incompatible combinations, recording defaults, redaction, empty responses, terminal output; production CLI controlled fixture; regression tests; Windows/Linux native tests.
- [x] Archive record, commit, push, stop.

## Verification evidence

### Native Windows

- `cargo test --manifest-path cli/Cargo.toml --bin gev -- --nocapture`: 196 passed, 0 failed, 3 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --no-fail-fast`: 25 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command --no-fail-fast`: 11 passed, 0 failed.
- Full `cli --all-targets`: all other targets passed; `se3_embedded` 23 passed / 1 failed (`interrupt_guard_restores_the_previous_handler`, unrelated Windows console environment; failed identically isolated).
- `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`: all runtime/transport/session/shell/integration targets passed; `ai_client` 13 passed; `ai_session` 16 passed; `se1_shell` 54 passed; `se3_a_admission` 4 passed; 3 `launch::windows::console_probe_tests` failed at fixture `rustc` spawn (OS error 206 command line too long), reproduced isolated and unrelated.
- `cargo test --manifest-path tui/Cargo.toml --all-targets --no-fail-fast`: all targets passed (744 lib, 7 bin, 5+2+9+2 integration).

### Native Debian WSL (clean detached ext4 worktree at `16fccd7`)

- `cargo test --locked --manifest-path cli/Cargo.toml --all-targets --no-fail-fast`: all targets passed — unit 197 passed / 3 ignored; cli_ask 25; cli_command 13; cli_delegate 27; cli_model 4; cli_pipes 69; cli_recovery 1; cli_setup 3; se3_embedded 24 (including interrupt handler restoration).
- `cargo test --locked --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`: all targets passed — lib 503; ai_client 14; ai_host_proof 5; ai_real_provider 2; ai_session 16; ai_stored 3; c1_downgrade_gate 1; se1_collector_memory 1; se1_shell 52; se2a1_unix 17 + probes 5 + reclamation 5; se2a2_unix 18; se2a3_unix 51; se2h2_unix 7; se2h3b_linux 11; se3_a_admission 3; se1_collector_perf 1 ignored.
- Task-owned WSL worktree removed after verification.
