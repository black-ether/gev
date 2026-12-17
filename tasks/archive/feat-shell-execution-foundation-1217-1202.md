# feat — SE1 shell-execution foundation

Agent: Coder S (Hermes, coder-s profile)
Started: 2026-12-17 12:02 +0800 CST
Completed: 2026-12-17 12:45 +0800 CST

## Report

- Outcome: done (implementation + local verification complete; SE1 is awaiting independent evaluation, not accepted).
- What changed:
  - New `ai/src/exec/mod.rs`: pinned SE1 contract types (`ExecutionId`, `ExecDialect`, `ResolvedShell`, `PreparedExecRequest`, display-safe `ApprovalRequest`, `ExecControl`, `ExecutionSink`, `ExecOutcome`, `CleanupStatus`, `ExecResult`, `OutputExcerpt`/`OutputLimits`, `ExecScope`, `ShellExecutor`, `ExecHandle`), strict SHELL grammar with duplicate-JSON-field rejection before map parsing, SHELL marker detection, J-1 child-environment preparation (shell-init/supervisor internals removed, deterministic additions, credential exclusions applied last), lexical cwd resolution, and execution recording helpers/custody joiner. No production subprocess path.
  - New `ai/src/exec/collector.rs`: pure bounded merged-stream collector (incremental UTF-8 replacement, streaming ANSI/control sanitiser, 25% head / 75% tail retention, exact observed/retained/omitted byte+line counts, chunking independence, bounded working memory).
  - New `ai/src/exec/mock.rs` (test-gated): scriptable `MockExecutor` with call/request/control observation, blocking-until-cancelled mode, sink progress emission, no process access.
  - `ai/src/lib.rs`: exported `exec`.
  - `ai/src/client/config.rs`: `Capabilities { need, shell }`, `shell` default false (documented asymmetry with `need`).
  - `ai/src/profile.rs`: `[capabilities] shell` parsing/strictness, default false, resolution, template, render/capture, generalized span-preserving editing for both capabilities across section/dotted/inline-table forms.
  - `ai/src/context.rs`: SHELL instruction layer appended only when the turn snapshot enables shell; shell-off composition byte-identical.
  - `ai/src/session.rs`: executor/scope/sink attachment; `turn_shell_enabled()` snapshot enforcement; SHELL arbitration before NEED; preparation (cwd resolution + existence, timeout clamp to 600 s, environment with credential exclusions last, API-key env name excluded); one-shot pending approval with ID checked before consumption; approve/deny/cancel_execution; worker dispatch at approve only (cwd/executable existence re-check at worker start; `SpawnFailed`), `execution_start` at committed dispatch with `process_started: false`; terminal result channel; outcome variants (`ApprovalRequested`, `ExecutionDenied`, `ExecutionRefused`, `ExecutionCompleted` + display-safe summary); observation formatting with delimiter escaping, truncation footer and visible cleanup status; cumulative observation budget enforced before history insertion; attempt cap and must-answer exhaustion path shared with NEED; cancel/reset/drop pending invalidation and custody transfer.
  - `ai/src/ailog.rs`: `execution_start` / `execution_attempt` / `execution_end` records (attempts always `executed: false`; end exactly-once; late records use `turn_amend`), additive `turn_end` shell aggregates omitted entirely when no shell activity.
  - Compatibility: `ai/tests/ai_session.rs` outcome-tag arms and `tui/src/app/ai_panel/conversation.rs` ignore arms for the new `Outcome` variants (no CLI/editor execution wiring; compile compatibility only).
  - New `ai/tests/se1_shell.rs`: 21 deterministic Session integration tests covering B8 tests 1–14 (disabled capability, no executor, strict grammar, arbitration, one-shot approval/identity/invalidation, exact prepared request + display-safe projection, repetition/origin, cancellation, custody with/without logger, budgets + NEED exhaustion, result/observation variants + escaping, executor substitution, recording order/scrubbing/shell-off logs, logger absence).
  - Tests added in `exec/mod.rs`, `exec/collector.rs`, `exec/mock.rs`, `context.rs`, and `profile.rs` (grammar ceiling/duplicates, collector accounting, env policy, projection, prompt layer, shell capability/profile/edit).
  - No manifest/lockfile changes; no dependencies added; `cli/`, daemon protocol and `gev -c` untouched.
- How (key decisions):
  - `ApprovalRequest` is a separate projection without the env map; `Outcome::ApprovalRequested` carries it, never `PreparedExecRequest`.
  - Approve/deny check the pending `execution_id` before `Option::take`; stale IDs return false and cannot consume a newer pending entry; duplicate decisions find no entry.
  - Worker spawn only inside the approve transition; `ExecHandle` owns worker/control/logger clone; reset/cancel/drop cancel the control and hand the handle to the joiner, which joins and writes `execution_end` with or without a logger.
  - `execution_start` marks committed dispatch before the executor is called and carries `process_started: false`; `execution_end` is written after the worker result (once per execution ID).
  - Shell-off prompt and log output stay byte-identical (conditional shell aggregates and no new event kinds).
  - Downstream crates need only exhaustive-match compatibility arms for the new shared `Outcome` variants.
- Verification:
  - Local tests run on Windows (git-bash), Rust 1.100.0; exact revision recorded with the commit below (source tree unchanged between the final test runs and the commit apart from this task record).
  - `ai/`: `cargo test --all` — lib 349 passed; ai_client 11; ai_host_proof 5; ai_real_provider 2; ai_session 16; ai_stored 3; c1_downgrade_gate 1; se1_shell 21; doc-tests 0; 0 failed (408 passed total).
  - `cli/`: `cargo test` — 0 failed (2 ignored); one first-pass flaky failure in pre-existing `a8e_model_add_stored_provider_completes_and_answers` (unrelated to this change; passed isolated and on full rerun; no `cli/` files modified).
  - `tui/`: `cargo test` — 0 failed.
  - root `rrg`: `cargo test` — 0 failed.
  - `cargo check --all-targets` passed for root, `cli/`, `tui/` (downstream compatibility); `ai/` all-targets passed.
  - No production process spawning: no `std::process` or `Command` references in `ai/src/exec/` or SE1 `session.rs` changes.
  - Exact tested revision: `9a4a12dcb88b41bb2673f4d83ccee021565cdc49` (implementation commit on `shell-execution`; local suites rerun on this commit and all passed).
  - CI: submitted on push — run https://github.com/black-ether/gev/actions/runs/49978972204 for `9a4a12dcb88b41bb2673f4d83ccee021565cdc49`, status `queued` at submission (pending, not reported as passed).
- Left over: SE1 awaits independent evaluation and is not accepted; CI legs pending; SE1-F and SE2 not started.

## Prompt

Use SE0-FINAL-AMENDED-SPECIFICATION.md as the authoritative design and Part B as the implementation contract.
"C:\Users\ncode\scripts\gev-docs\SE0-FINAL-AMENDED-SPECIFICATION.md"

Baseline: af8d8c7992cbb9c255992898e0a33d05e6c17cf6. Verify the actual branch and repository state before editing.

Follow the existing Flowork implementation and acceptance process.
Establish the shared, replaceable shell-execution foundation in gev-ai. Prove the complete execution request, authorization, dispatch, result and recording lifecycle using fake providers and mock executors only.
In addition to Part B:
- Approval outcomes expose a display-safe projection of the prepared request, never its complete environment map.
- Check approval identity before consuming the pending entry. Stale decisions must not affect newer pending requests.
- Worker custody and cleanup must operate with or without an attached logger.
- Enforce the cumulative observation budget before inserting an observation into history.
- Reject duplicate JSON fields during parsing, before any map representation can erase them.
- Define execution_start as committed execution dispatch. Do not imply that the OS process successfully started.
- Verify downstream crate compatibility after extending shared public types. Preserve existing behavior and avoid unrelated changes.
- No production subprocess spawning.
- No CLI or editor execution wiring.
- No platform-specific process code.
- No dependency additions.
- No daemon protocol modifications.
- No capability freshness change; that belongs to SE1-F.
- No terminal control, delegation or context-management experiments.
- No speculative execution strategies or extension framework.
Preserve existing NEED behavior and the logging-off guarantee.
Complete all required Part B tests, including executor substitution, strict grammar, approval identity, cancellation, custody transfer, budget exhaustion, recording and disabled-capability behavior.

Run targeted local tests followed by the required regression suites. Record actual test counts, exact tested revision and CI status.

Submit cross-platform CI without prolonged polling. Do not report unfinished or unexecuted tests as passed.
Commit the implementation and provide the Flowork close-out record.

Mark SE1 as awaiting independent evaluation, not accepted.

Do not proceed to SE1-F or SE2 without acceptance.

## State at start

- Branch `shell-execution`, HEAD `af8d8c7992cbb9c255992898e0a33d05e6c17cf6`, clean tree.
- Baseline matches the specification's baseline.
- SE1 is awaiting independent evaluation after this slice; not accepted.

## Requirements checklist

- [x] `ai/src/exec/` contract types + `ShellExecutor`/`ExecutionSink` traits + custody joiner
- [x] Bounded collector: head+tail, exact counts, UTF-8 replacement, control sanitisation, chunk independence, 10 MiB memory measurement
- [x] Scriptable mock executor (test-gated): canned results, call counting, blocking-until-cancelled, sink progress
- [x] `Capabilities.shell` config/profile/template/span editing; default false
- [x] Strict SHELL grammar with duplicate-JSON-field rejection and fail-closed NEED arbitration
- [x] Prompt support appended only when shell enabled; shell-off byte-identical
- [x] Session preparation (cwd, timeout clamp, J-1 env with credential exclusions last), approval projection
- [x] One-shot approval with identity check before consumption; approve/deny/cancel/reset/drop
- [x] Worker dispatch, cancellation, custody transfer with or without logger
- [x] Budgets: shell attempts, cumulative observation budget enforced before history insertion, NEED unchanged
- [x] Result → history observation formatting; delimiter escaping; cleanup visible
- [x] ailog `execution_start`/`execution_end`/`execution_attempt`, turn_end aggregates, shell-off byte-identical
- [x] All B8 deterministic tests (1–15)
- [x] Downstream crate compatibility (rrg, tui, cli) and existing suites pass
- [x] Targeted + regression suites with actual test counts, tested revision, CI status (CI pending submission on push)
- [x] Commit + Flowork close-out
