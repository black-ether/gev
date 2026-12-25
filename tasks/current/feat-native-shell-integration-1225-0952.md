# NT1 Step 3 — native SHELL integration

## Implementation handoff for Pi

Implementation revision `c374986301410b56f2b2ace5e0eb0a90d0a108ef` on `feat/agent-cli-usability`. Verification and Flowork closeout remain active. The Step 3 delivery also includes the Step 2 record close at `7960af2`.

### Implementation

- `ai/src/session/native.rs` owns staged invocation slots, pinned replay route, and outbound context sizing. It accepts only validated provider batches, uses provider index order, keeps a single live execution and issues one follow-up after all slots settle. Cancellation records the live slot and queued skips, retires through custody, and discards the staged exchange. The next queued launch occurs on a later poll so the host can observe the preceding execution's retirement.
- `ai/src/client/{protocol,transport}.rs` carries explicit advertisement authority, common request tracing, timing and usage, ordered native calls, independent reasoning carriers and stable provider extras. Bad completion envelopes reject the batch. Malformed or unknown call arguments are correlated local errors. Provider IDs, names, frames, error bodies, argument bytes, retained usage and queued delta metadata have separate bounds. Cross-origin redirects on advertised tool requests fail explicitly to keep replay on the selected origin.
- The existing collector and terminal projection supply bounded inline output. Session validates cwd and clamps the typed timeout before dispatch. Executable and cwd are rechecked at worker entry. The pinned child environment, cancellation and custody machinery stay in charge of launch and cleanup. The configured input warning and the independent 8 MiB encoded request bound apply. A context failure after a drained batch blocks further replay until reset.
- The CLI attaches the executor only on the existing eligible embedded route. Final stdout comes from the answer sink after the tool batch. Daemon and editor remain tool-free and daemon IPC is version 10. Legacy marker text is inert across content, reasoning and tool output. Textual requests, synthetic feedback and cumulative shell budgets are removed.
- Both recorders emit `native_invocation`, `native_result` and `native_batch`, native request/response protocol and ordered call metadata, and linked execution records. The new follow-up's `request_start.consumes` is an ordered array of origin, invocation, provider ID and zero-based wire message index. Assistant arguments replay verbatim to the pinned route. Recording withholds sensitive nested argument strings, including malformed strings it cannot prove safe. The embedded recorder retires ended claim entries so its fixed live tracking capacity can account for later requests and executions.

### Checks performed on Windows

- `cargo check --manifest-path ai/Cargo.toml --tests`, `cargo check --manifest-path cli/Cargo.toml --tests` and `cargo check --manifest-path tui/Cargo.toml --tests`. The AI and CLI test builds retain existing unused import and helper warnings.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire production_wire` (3 passed). Covers non-SSE 200s, empty and bare-DONE streams, unsolicited calls, alias and signature replay, bounded raw usage, chunked oversized error bodies and cross-fragment bounds.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell native_` (5 passed) and `cargo test --manifest-path ai/Cargo.toml --test se1_shell retired_shell_and_need_text_are_inert` (1 passed). Covers gated sequential drain, stale execution ID, cancellation and custody transfer, refusal and sibling success, literal output, timeout clamping, synchronous recording links and nested argument scrubbing, and continuation past the retired count and byte limits.
- Exact `cli_ask` filters passed (4 tests total) for `production_embedded_shell_runs_repeat_commands_and_feeds_results_back`, `production_shell_off_and_ineligible_routes_stay_executor_free`, `production_command_mode_with_a_shell_profile_remains_generation_only` and `production_empty_and_reasoning_only_responses_fail_without_execution`. The first test uses real embedded execution, piped stdin, ordered tool results, exact final stdout and embedded recording links.
- `git diff --check` passed. Full suites, release builds, platform acceptance and CI were outside this assignment.

### Verification still open

- [ ] Restore the non-NEED regressions removed in `69af82e^..69af82e`. Start with the deleted cases in `ai/tests/ai_session.rs`, `ai/tests/ai_stored.rs`, `ai/tests/se1_shell.rs`, `cli/tests/cli_pipes.rs` and the editor AI tests, including non-NEED cases formerly in `fetch_stream.rs`. Keep the retired protocols out of the restored fixtures.
- [ ] Run the remaining Step 3 targets from the plan. Exercise the full native wire and shared client/session/host targets, execution/custody and recording/replay fixtures, CLI ask/command/daemon/embedded targets, and editor context/proposal paths. The migrated Unix fixture paths were edited on Windows and still need Unix compilation and execution. Step 2 recorded Windows console-probe and interrupt-fixture limitations on this host. Those cases were outside the focused run.
- [ ] Verify cleanup-blocked siblings, native replay rejection and reset, hard-context failure, embedded claim retirement past 17 executions and 24 requests, recording degradation and late terminal rows. Check request sidecars and replay linkage by local invocation ID when provider IDs and arguments are scrubbed.
- [ ] Verify native platform custody and cancellation paths under the repository gates. The existing empty-command backend guards and the two cwd checks are retained pending launcher operand and cwd failure coverage. Step 5 owns real-provider replay and termination rules and the gevh legacy/native linkage checks. Step 4 owns private overflow storage.
- [ ] Correct any remaining failures and complete Flowork verification and closeout from this active record.

- Agent: Codex
- Started: 2026-12-25 09:52:15 +0800
- Baseline: `7960af2` on `feat/agent-cli-usability`, containing `54a9535` and `69af82e`. No active Step 3 record was present in the checkout or upstream baseline.
## Scope-changing follow-up (Pi takeover)

Take over NT1 Step 3 from Codex on `feat/agent-cli-usability`.

- Implementation: `c374986`
- Active Flowork task record: `0ca8c14`

Fetch origin and continue the existing task record under Flowork. Do not create a separate task.

Complete the remaining verification and closeout steps:

- Restore the non-NEED regression coverage lost during Step 2.
- Verify integrated native SHELL execution, ordered multi-call batches, correlated results, cancellation and recording.
- Verify complete removal of textual SHELL and cumulative execution caps.
- Verify preservation of execution safety, custody, capability freshness, credential protection and tool-free behavior.
- Verify IPC v10 and explicit mixed-version rejection.
- Run affected local regression suites.
- Investigate failures and correct demonstrated defects within Step 3 scope.

Review the 8 MiB request bound documented by Codex. Establish its purpose, whether it is inherited or newly introduced, and what happens when accumulated history exceeds it. Report any conflict with the accepted no-cumulative-cap policy before changing it.

Do not redesign working implementation or introduce new features.

Complete the existing task record, commit and push the verified implementation, and submit for independent evaluation.

Do not start Step 4. Do not modify other project documentation without explicit permission.


## Original prompt

NT1 Steps 1 and 2 have been independently accepted at `54a9535` and `69af82e` respectively.

Implement NT1 Step 3 under Flowork, following the revised `docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md` and accepted NT0 design.

Integrate native SHELL into production Session and hosts, replacing textual SHELL in the same implementation slice.

- Use the accepted native wire foundation and existing bounded output collector.
- Execute native calls sequentially in provider order, with correlated results and one follow-up request after the batch completes.
- Preserve execution safety, custody, cancellation, capability freshness, credential protection and recording.
- Remove textual SHELL parsing, invocation syntax, obsolete protocol machinery, cumulative attempt/round/observation caps and must-answer feedback.
- No textual fallback or dual-protocol production support.
- Address the Step 3 integration obligations recorded in the revised plan.
- Preserve plain Q&A, command generation, file/stdin context and editor functionality.

Do not implement overflow storage, parallel execution, Anthropic support or CLI progress visualization.

**Implementation-only assignment**

Your responsibility is implementation, not comprehensive verification or closeout.

- Implement production changes and essential integration fixtures.
- Run compilation checks and only the focused tests necessary to establish that the implementation is coherent and functional.
- Do not run full regression suites, comprehensive platform verification, release builds or CI.
- Leave restoration of the non-NEED regression coverage lost during Step 2 to the verification agent.
- Do not perform implementation closeout or request independent evaluation.

**Handoff**

Before stopping:

- Commit and push the implementation.
- Update the existing active Flowork task record with the implementation revision, completed work, checks performed, known issues and exact remaining tasks.
- Leave unfinished verification and closeout steps explicitly unchecked.
- Keep the task active rather than archiving it.
- Include enough implementation context for Pi to resume without reconstructing your session.

Stop after the implementation handoff. Pi will take ownership of verification, necessary corrections and closeout using the same task record.

## Requirements

- [x] Implement native wire, sequential Session batches and host integration
- [x] Remove textual SHELL and cumulative control paths
- [x] Integrate safety, custody, cancellation, freshness and secret protection
- [x] Implement correlated native records in both sinks and bump the IPC version
- [x] Compile affected packages and run focused integration fixtures
- [x] Record the implementation revision, focused checks and remaining work for Pi
- [ ] Restore non-NEED coverage lost during Step 2 and complete remaining verification
- [ ] Close out under Flowork
