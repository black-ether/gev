# feat — native SHELL wire foundation (NT1 Step 1)

## Report

- Outcome: **done locally; awaiting independent evaluation**. NT1 Step 1 only —
  no Step 2, production activation, overflow storage, Session integration, NEED
  removal, Anthropic support or parallel execution.
- What changed:
  - `ai/src/client/protocol.rs`: one native `shell` function declaration with
    the resolved dialect and default cwd in its description; strict typed
    argument decoding (no coercion/repair); structured `Message`
    system/user/assistant/tool-results boundary; `NativeCall`, `ToolResult`,
    `ReasoningReplay` and `CompletedResponse`; `AiEvent::Completed`; structured
    request encoding that preserves the exact existing tool-free request shape
    when no tool is requested.
  - `ai/src/client/transport.rs`: fixture-access `spawn_native_request`; bounded
    per-index streamed tool-call assembly with unique nonempty IDs, function
    type/name, identical identity-repeat acceptance, argument fragment assembly,
    strict terminal/EOF checks, reasoning alias de-duplication and replay
    capture, trailing usage collection, provisional events, bounded frame/error
    body/argument/call-count/reasoning/text allocations, cancellation and zero
    call admission on any failed/partial batch. The legacy production path is
    kept through `StreamMode::Legacy`; existing config/auth/redirect/proxy,
    error, usage and tool-free behavior is unchanged.
  - `ai/src/client/models.rs` and `ai/src/session.rs`: exhaustive handling of
    the new event only; production request dispatch still uses the old
    tool-free path and never emits `Completed`.
  - `ai/tests/ai_native_wire.rs`: 13 blocking-socket fixtures plus protocol
    encoding/decoding checks; stub connections are counted and asserted zero
    dropped.
- How: all wire JSON stays inside `client`; reused existing cancellation, HTTP
  redirect/credential transport, error formatting, usage conversion and
  duplicate-JSON checker (`exec::reject_duplicate_json_fields` / command bound)
  rather than adding another transport or configuration layer.
- Exit evidence coverage:
  - Split frames: `split_frames_assemble_a_complete_batch_and_check_request_wire`.
  - Interleaved multi-call ordering and repeated identity aliases:
    `interleaved_multi_call_response_orders_by_index_and_repeats_identity_aliases`.
  - Reasoning aliases and usage trailers:
    `reasoning_aliases_do_not_duplicate_displayed_text_and_usage_trailer_is_collected`.
  - Malformed arguments / unknown calls as correlated slot errors:
    `malformed_arguments_and_unknown_calls_are_correlated_slot_errors`.
  - Malformed/unknown/duplicate/ambiguous wire calls and malformed SSE:
    `duplicate_and_ambiguous_call_identities_block_the_batch`,
    `malformed_wire_calls_and_sse_data_block_the_batch`.
  - Partial batch admits zero calls:
    `partial_batch_admits_zero_calls`.
  - Clean and broken EOF:
    `clean_eof_text_answer_completes_and_broken_eof_blocks_completion`.
  - Truncation/terminal failure:
    `truncation_and_terminal_failures_block_partial_tool_batches`.
  - Cancellation:
    `cancellation_returns_without_completed_event_and_closes_the_socket`.
  - Bounded allocations (frame, arguments, calls, reasoning, text, error body):
    `bounded_allocations_reject_oversized_wire_data_without_admitting_calls`.
  - Single declaration, strict typed arguments and tool-free shape preservation:
    `shell_declaration_and_structured_message_encoding_preserve_tool_free_shape`,
    `shell_argument_decoding_is_strict`.
- Verification (tested implementation revision
  `a767019e0d00fd97fa490fb6fcc1e9aa187ee7d4`, native Windows; final archive
  record commit follows):
  - `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`:
    `ai_native_wire` 13 passed; `ai_client` 13 passed; `ai_session` 16 passed;
    `ai_host_proof` 5 passed; `ai_stored` 3 passed; `se1_shell` 54 passed;
    `se2b3_windows` 4 passed; `se3_a_admission` 4 passed; all other integration
    targets passed (1 ignored perf probe); lib 683 passed with only the three
    pre-existing documented Windows `launch::windows::console_probe_tests`
    failures (OS error 206 from the shared target's long `rustc` fixture
    command line, reproduced isolated and recorded in
    `tasks/archive/feat-agent-cli-usability-1224-2227.md`).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask --test
    cli_command --test se3_embedded --no-fail-fast`: `cli_ask` 25 passed,
    `cli_command` 11 passed, `se3_embedded` 23 passed / 1 failed
    (`interrupt_guard_restores_the_previous_handler`, the same documented
    non-interactive Windows `GenerateConsoleCtrlEvent` environment failure,
    unrelated to this change).
  - TUI context/proposal regressions: `proposal` 4 passed; `fetch_stream` 35
    passed.
  - All four standalone checks passed:
    `cargo check --manifest-path Cargo.toml --all-targets`,
    `cargo check --manifest-path ai/Cargo.toml --all-targets`,
    `cargo check --manifest-path cli/Cargo.toml --all-targets`,
    `cargo check --manifest-path tui/Cargo.toml --all-targets`.
  - `cargo clippy --manifest-path ai/Cargo.toml --all-targets`: no new
    diagnostics in changed lines; only pre-existing warnings remained.
  - `git diff --check` clean; new test file `rustfmt --check` clean;
    `protocol.rs` `rustfmt --check` clean.
  - Release binary size baseline under comparable local Windows release build:
    `target/release/gev.exe` 10,390,016 bytes before → 10,455,040 bytes after
    (+65,024 bytes, +0.63%); no new dependency.
- Left over: independent evaluation; no CI dispatched/polled (not requested or
  authorized), no push/merge; Step 2 not started. Pre-existing untracked owner
  specifications `docs/NT0-NATIVE-TOOL-CALLING-DESIGN-CODEX.md` and
  `docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md` remain untouched/uncommitted.
  Linux/macOS native runs were not performed for this Windows-only verification;
  the change is platform-neutral in `gev-ai`.

- Agent: Pi
- Started: 2026-12-25 01:12:24 +0800 CST
- Completed: 2026-12-25 01:33:38 +0800 CST
- Baseline: `f1bb59a3d79b81a9138522f099a3769b513d299c`, branch
  `feat/agent-cli-usability`; pre-existing untracked owner specifications were
  `docs/NT0-NATIVE-TOOL-CALLING-DESIGN-CODEX.md` and
  `docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md`.

## Original prompt

Implement Step 1 of `NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md` under Flowork.

Use the accepted NT0 design and NT1 plan as governing specifications.

Implement the native wire foundation only. Keep production behavior unchanged until the planned atomic cutover.

Preserve existing execution, custody, host safety, credential protection, configuration, authentication, usage accounting and tool-free request behavior.

Do not implement overflow storage, Session integration, NEED removal, Anthropic support or parallel execution in this step.

Verify the plan's exit evidence, run affected local tests and submit for evaluation before proceeding to Step 2.

Do not introduce speculative abstractions or duplicate existing infrastructure.

## Requirements checklist

- [x] Extend `ai/src/client/{protocol,transport}.rs` with one native `shell`
      declaration, structured assistant/tool messages, bounded per-index
      assembly and a completed-response event.
- [x] Keep fixture access before production activation; production request
      behavior remains unchanged (tool-free shape, config/auth, usage,
      logging and error behavior).
- [x] Blocking-socket fixtures cover split frames, interleaved multi-call
      responses, aliases and usage trailers, malformed/unknown/duplicate calls,
      clean and broken EOF, truncation, cancellation and bounded allocations.
- [x] A partial batch admits zero calls.
- [x] Do not implement overflow storage, Session integration, NEED removal,
      Anthropic support or parallel execution.
- [x] Run affected local tests, record evidence and submit for evaluation
      before Step 2; no Step 2 work started.
