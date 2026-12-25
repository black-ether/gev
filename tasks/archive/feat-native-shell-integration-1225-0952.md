Agent: Codex (implementation), Pi (verification, closeout and post-acceptance closeout), Ether (independent acceptance)
Start time: 2026-12-25 09:52:15 +0800
End time: 2026-12-25 12:11:14 +0800

- Outcome: done — independently accepted by Ether at `783742d` (closeout `e715b1d`); acceptance closeout completed test-only (F1) with no production changes.

## Requirements checklist

- [x] Implement native wire, sequential Session batches and host integration
- [x] Remove textual SHELL and cumulative control paths
- [x] Integrate safety, custody, cancellation, freshness and secret protection
- [x] Implement correlated native records in both sinks and bump the IPC version (daemon IPC v10)
- [x] Compile affected packages and run focused integration fixtures
- [x] Record the implementation revision, focused checks and remaining work for Pi
- [x] Restore the non-NEED regression coverage lost during Step 2
- [x] Verify integrated native SHELL execution, ordered multi-call batches, correlated results, cancellation and recording
- [x] Verify complete removal of textual SHELL and cumulative execution caps
- [x] Verify preservation of execution safety, custody, capability freshness, credential protection and tool-free behavior
- [x] Verify IPC v10 and explicit mixed-version rejection (v3/v9/v11)
- [x] Run affected local regression suites on Windows and native WSL Unix
- [x] Investigate failures and correct demonstrated Step 3-scope defects
- [x] Review and report the 8 MiB request bound without changing it
- [x] Complete this existing task record, commit and push the verified implementation
- [x] Submit for independent evaluation
- [x] Do not start Step 4 or modify other project documentation
- [x] Complete the post-acceptance closeout at `783742d` / `e715b1d`
- [x] Correct the scheduling-racy F1 cancellation regression test to assert lifecycle guarantees rather than worker scheduling order
- [x] Verify the corrected test through repeated isolated and parallel runs
- [x] Preserve accepted production behavior; no Step 4, context-management or unrelated documentation changes
- [x] Record H1, recording edge-path risks and gevh recording compatibility as Step 5 verification obligations
- [x] Record the 8 MiB request-bound behavior as superseded by the upcoming context management milestone
- [x] Commit and push the acceptance closeout

## What changed

- Implementation revision `c374986301410b56f2b2ace5e0eb0a90d0a108ef` on `feat/agent-cli-usability` (baseline `7960af2`, containing Step 1 `54a9535` and Step 2 `69af82e`), with the Step 2 record close at `7960af2`.
  - `ai/src/session/native.rs` owns staged invocation slots, pinned replay route, and outbound context sizing. It accepts only validated provider batches in provider-index order, keeps one live execution, settles slots independently, emits one correlated assistant+tool-result exchange and one follow-up, discards cancelled exchanges, and records queued skips.
  - `ai/src/client/{protocol,transport}.rs` carries explicit advertisement authority, common request tracing, timing/usage, ordered native calls, independent reasoning carriers and provider extras. Bad completion envelopes reject the batch; malformed/unknown arguments become correlated local errors. Provider IDs, names, frames, error bodies, argument bytes, retained usage and queued metadata have separate bounds. Cross-origin redirects on advertised tool requests fail explicitly.
  - Bounded inline collection/terminal projection remains in charge of output. Session validates cwd and clamps timeout before dispatch; executable/cwd are rechecked at worker entry. Pinned environment, cancellation and custody remain responsible for launch/cleanup. The input warning and 8 MiB encoded request bound apply. A context failure after a drained batch blocks further replay until reset.
  - The CLI attaches the executor only on eligible embedded routes. Daemon and editor stay tool-free; daemon IPC is version 10. Legacy marker text is inert in content, reasoning and tool output. Textual SHELL parsing/markers/prompt syntax, synthetic feedback, cumulative attempt/observation/round caps and must-answer remain removed.
  - Both recorders emit `native_invocation`, `native_result`, `native_batch`, native request/response protocol/call metadata and linked execution records; `request_start.consumes` links origin, invocation, provider call ID and wire message index. Arguments replay verbatim to the pinned route; recording withholds sensitive nested argument strings including malformed ones. The embedded recorder retires ended claims so fixed live tracking capacity does not become a total request/execution limit.
- Verification corrections in commit `783742d` (no production-code redesign or new features):
  - Restored the non-NEED editor regressions lost in Step 2 as `tui/src/app/tests/ai_stream.rs` (8 cases: full-policy byte pin, partial-answer cancel, pre-token cancel, thinking-only cancel, cancel-claim logging, error history rule, worker disconnect, disconnect entry-index reset) and added 2 editor tool-free cases.
  - Added Step 3 verification coverage in `ai/tests/se1_shell.rs`: hard 8 MiB context failure (initial refusal and post-drain block/reset), cleanup-blocked sibling in one native batch, replay rejection on model/endpoint change plus reset, embedded recorder claim retirement across 26 requests and 24 executions, request/response sidecar scrubbing with invocation-ID linkage for provider IDs and arguments in both sync and embedded recorders, and late terminal execution rows/amendments after cancellation. Extended the terminal retention test for the intentional removal of marker escaping (test-only change in `ai/src/exec/terminal.rs`).
  - Added daemon tool-free coverage and explicit IPC mixed-version refusal tests for v9 and v11 in both directions in `cli/tests/cli_pipes.rs`.
- Acceptance closeout (test and record only; accepted production behavior unchanged):
  - Ether's independent E1 evaluation accepted NT1 Step 3 at implementation `783742d` and closeout `e715b1d` (no blocker/high/medium production findings; Low F1 test flake and H1 strictness note plus recording/gevh risks).
  - Commit `96dc5bd` corrects F1 in `ai/tests/se1_shell.rs`: `native_cancellation_discards_the_batch_and_records_unstarted_siblings` no longer requires `execution_start` to follow `turn_end`. It asserts the actual guarantees: one cancelled execution and end record linked to invocation 0, start before end, a cancelled terminal outcome, `execution_end` follows the closed turn via `late_execution_end`, and `late_execution_start` appears if and only if the start row itself landed after `turn_end`. Both valid worker-scheduling interleavings pass.
  - Updated `docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md` Step 5 to carry H1, H2 recording edge-path risks and H3 gevh compatibility forward as verification obligations.
  - The accepted 8 MiB request-bound behavior is recorded here as superseded for its long-term limit/threshold/reset policy by the upcoming context management milestone; acceptance at `783742d` was scoped to fail-safe behavior only, and this closeout changes neither production nor that bound.

## How

- 8 MiB request bound review: `MAX_REQUEST_BYTES = 8 * 1024 * 1024` in `ai/src/session/native.rs` is newly introduced by `c374986`, not inherited from `69af82e` (the prior code had only the soft token input warning and the now-removed cumulative attempt/observation caps). Its purpose is to bound outbound provider context independently of tool counts and the input warning, fulfilling the NT0/plan requirement to protect outbound context independently of observation totals and fail explicitly if context cannot fit; it aligns with `docs/ENGINEERING.md` "A hard request-size bound protects provider context across complete exchanges." It is not a cumulative execution cap and therefore does not conflict with the accepted no-cumulative-cap policy.
- Behavior when history exceeds the bound: `build_outbound` serializes the complete request (system + history + staged tail) and returns `Refusal::ContextTooLarge` above 8 MiB. An initial send refuses before dispatch/history mutation (the soft-cap gate may first return `CapWarning` for oversized input). After a drained native batch, `commit_native_batch` sets `replay_blocked`, records `native_batch` status `context_limit`, emits the explicit `native tool exchange exceeds the request context bound` notice, discards the staged assistant/tool exchange rather than committing it, and ends the turn as an error; subsequent sends require `reset` (the retained oversized history can trigger the input warning once more before `ReplayRequiresReset`). `reset` clears history and the replay block. No change was made to this bound.
- No textual-fallback/dual-protocol or cumulative-cap production path was introduced. Direct source inspection confirmed no production references to retired marker parsing, `ParsedShellRequest`, `MAX_SHELL_ATTEMPTS`, `MAX_SHELL_OBSERVATION_BYTES`, `must_answer`, `cap_stopped`, or synthetic user feedback; `SOFT_CAP_TOKENS` remains the accepted input warning and per-process command/timeout bounds remain.
- Verification ran against implementation `c374986` plus test/correction commit `783742d`; the verification closing commit `e715b1d` changed the task record only. The post-acceptance closeout changes only the F1 test (`96dc5bd`) and this record/Step 5 plan obligations; accepted production behavior is unchanged. No Step 4 work, overflow storage, parallel execution, Anthropic support, CLI progress visualization, or unrelated project documentation was changed.
- Accepted 8 MiB scope and supersession: `e715b1d`/E1 acceptance judged only fail-safe behavior (no history corruption, duplicate execution or lifecycle compromise). The longer-term limit/threshold/reset policy is superseded by the upcoming context management milestone; no bound change was made here.

## Verification

Per-target results on Windows at `783742d`:

- `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`: lib 675 passed, 3 pre-existing `launch::windows::console_probe_tests` failed before execution with OS error 206 (fixture command line too long; documented environment limitation). All integration targets passed: `ai_client` 13, `ai_host_proof` 5, `ai_native_wire` 20, `ai_real_provider` 2, `ai_session` 11, `ai_stored` 3, `c1_downgrade_gate` 1, `se1_collector_memory` 1, `se1_collector_perf` 0 passed/1 ignored, `se1_shell` 60, `se2b3_windows` 4, `se3_a_admission` 4; Unix-only targets ran 0. A terminal retention test failure found in the baseline run was corrected test-side and passes.
- `cargo test --manifest-path cli/Cargo.toml --all-targets --no-fail-fast`: binary unit 196 passed/3 ignored; `cli_ask` 25, `cli_command` 11, `cli_delegate` 26, `cli_model` 4, `cli_pipes` 50, `cli_recovery` 1, `cli_setup` 3 passed; `se3_embedded` 23 passed with the pre-existing Windows non-interactive console limitation `interrupt_guard_restores_the_previous_handler` failing.
- `cargo test --manifest-path tui/Cargo.toml --all-targets --no-fail-fast`: lib 717 passed; main 7; `ai_a7a` 5; `golden` 2; `highlight` 9; `state_cli` 2 passed. This includes the 10 restored/added `ai_stream` tests.

Per-target results on Debian WSL Unix (ext4 native worktree) at `783742d`:

- `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`: lib 495 passed; `ai_client` 14, `ai_host_proof` 5, `ai_native_wire` 20, `ai_real_provider` 2, `ai_session` 11, `ai_stored` 3, `c1_downgrade_gate` 1, `se1_collector_memory` 1, `se1_shell` 58, `se2a1_unix` 17, `se2a1_unix_probes` 5, `se2a1_unix_reclamation` 5, `se2a2_unix` 18, `se2a3_unix` 51, `se2h2_unix` 7, `se2h3b_linux` 11, `se3_a_admission` 3 all passed.
- `cargo test --manifest-path cli/Cargo.toml --all-targets --no-fail-fast`: binary unit 197 passed/3 ignored; `cli_ask` 25, `cli_command` 13, `cli_model` 4, `cli_pipes` 71 (including explicit IPC v9/v11 both-direction rejection and daemon tool-free), `cli_recovery` 1, `cli_setup` 3, `se3_embedded` 24 all passed. `cli_delegate` had one parallel-run failure in untouched extension coverage (`extension_launch_releases_the_registry_lock_while_the_child_is_running`); isolated rerun passed, 4/5 further parallel full runs passed (one different untouched help test failed with ETXTBSY), and 3/3 serial full runs passed, indicating a pre-existing Linux parallel fork/copy-binary timing flake in extension tests, not Step 3 behavior.
- `cargo test --manifest-path tui/Cargo.toml --all-targets --no-fail-fast`: lib 708 passed/9 failed; all 9 failures are repository/visibility tests whose Git invocation resolves the HOME-relative WSL git wrapper under each test's isolated HOME (`$HOME/.local/git/...` absent), a known environment limitation; all 10 restored/added `ai_stream` tests passed both targeted and in the full lib run. Main 7, `ai_a7a` 5, `golden` 2, `highlight` 9, `state_cli` 2 passed.

- Focused affected coverage explicitly re-run and passing on both hosts where applicable: `ai_native_wire`, `se1_shell`, `ai_session`, `ai_stored`, `ai_client`, `ai_host_proof`, `cli_ask`, `cli_command`, `cli_pipes`, `se3_embedded`, editor `ai_stream`/context/proposal suites. `git diff --check` passed before the closing commit.

Post-acceptance F1 verification at `96dc5bd` (Windows):

- Isolated repeated exact-test runs: `cargo test --manifest-path ai/Cargo.toml --test se1_shell native_cancellation_discards_the_batch_and_records_unstarted_siblings -- --exact --quiet` passed **30/30** fresh-process runs.
- Parallel-target repeated runs: `cargo test --manifest-path ai/Cargo.toml --test se1_shell --quiet` passed **3/3** runs, **60/60 tests** each.
- `git diff --check` passed. No production file changed in `96dc5bd`.

## Left over

- No unresolved Step 3-scope defect remains after the F1 test-only correction. Independent acceptance is recorded at `783742d` / `e715b1d`; F1 correction is `96dc5bd`. Step 4 (private overflow storage) and Step 5 (real-provider/platform release verification and gevh linkage) remain out of scope and were not started.
- Step 5 verification obligations carried forward from the accepted E1 evaluation (also recorded in the Step 5 plan bullet):
  - **H1 — tool-free shape strictness:** Verify per-endpoint tool-free stream behavior for malformed/non-canonical tool-call shapes (non-SSE JSON `message.tool_calls`, top-level `tool_calls`, non-array choices, malformed SSE frames). Keep any added behavior as fixture-verified endpoint rules; Step 3 production was not reopened.
  - **H2 — recording edge paths:** Verify record completeness on failure paths: Session drop mid-batch can leave orphan `native_invocation` rows; key-resolution failure at batch commit records `native_batch` committed and extends history without a follow-up `request_start.consumes`; invalid-batch and host-cancel paths can omit native rows. No execution is lost or duplicated, and append-only orphan rows are inherent to the accepted SE3-D model.
  - **H3 — gevh recording compatibility:** Coordinate gevh's legacy/native reader fixtures, including a legacy-log fixture for the changed `consumes` shape, preservation of historical `need`/`retrieval` readability, and native-link projection or consistent gap reporting.
- 8 MiB request-bound policy supersession: Accepted behavior (initial pre-dispatch refusal; post-drain context-limit block/reset; fail-safe only) is historical for Step 3. Its long-term limit/threshold/reset policy is superseded by the upcoming context management milestone; this closeout made no production change.
- Pre-existing/environmental verification limitations: Windows console-probe OS error 206 and the non-interactive interrupt fixture; WSL `tui` 9 repository tests blocked by the HOME-relative git wrapper; WSL `cli_delegate` parallel fork/binary-copy ETXTBSY flake in untouched extension fixtures.
- `cli/src/daemon.rs` module comments still contain historical `{"version": 9, ...}` examples; not changed because the assignment prohibits modifying other project documentation without explicit permission.
- Pre-existing owner working-tree edits to `AGENTS.md` and `docs/Flowork.md` were present during the verification closeout and left untouched/uncommitted there; they were subsequently committed separately as `1e83c74` and are included in the acceptance-closeout push without modification.
- Final working tree after the acceptance-closeout commit: clean except the pre-existing untracked research report `docs/Pi-style context compaction and overflow recovery for Gev.md`, left untouched/uncommitted.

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

### Scope-changing follow-up (Pi takeover)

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

