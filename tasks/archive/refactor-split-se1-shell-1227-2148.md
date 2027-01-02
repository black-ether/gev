Agent: pi
Start time: 2026-12-27 21:47:36 +0800
End time: 2026-12-27 21:54:24 +0800

- Outcome: Split `ai/tests/se1_shell.rs` into 16 behaviour-focused test files plus a shared included harness, moved the code verbatim, updated live references, and verified the same 94 tests exist and pass. Committed separately.

## Requirements checklist

- [x] Split `ai/tests/se1_shell.rs` into smaller files by behaviour.
- [x] Move code only: no changes to assertions or product code.
- [x] Confirm the same tests exist before and after.
- [x] Confirm the tests pass before and after; test count unchanged.
- [x] Search workflows, scripts, Cargo manifests, docs and source for references before renaming test files.
- [x] Update live references and leave archived records alone.
- [x] Commit separately and archive the task record.

## What changed

- Replaced `ai/tests/se1_shell.rs` with behaviour-focused integration test files: `se1_shell_foundation.rs`, `se1_shell_limits.rs`, `se1_shell_recording.rs`, `se1_shell_raw_output.rs`, `se1_shell_custody.rs`, `se1_shell_logger_attachment.rs`, `se1_shell_windows.rs`, `se1_shell_native.rs`, `se1_shell_context_bound.rs`, `se1_shell_collector.rs`, `se1_shell_collector_native.rs`, `se1_shell_parallel.rs`, `se1_shell_parallel_spool.rs`, `se1_shell_events.rs`, `se1_shell_file_tracking.rs`, and `se1_shell_turn_summary.rs`.
- Added `ai/tests/support/se1_shell_harness.rs`, included verbatim by each test binary for shared stubs, session setup, fixtures, timing/event readers, and executor helpers.
- Updated live references in `ai/tests/se1_embedded_log.rs`, `ai/tests/se3_a_admission.rs`, `docs/ENGINEERING.md`, `docs/Pi-style context compaction and overflow recovery for Gev.md`, and the live `docs/SE2B1-*` / `docs/SE3-*` plans. Left `tasks/archive/` and `docs/archive/` records untouched.
- No product source files changed.

## How

Sliced the original file's top-level helper and test blocks into exact line ranges, assembled the shared harness and each behaviour file without editing test bodies or assertions, and deleted the original test target. Added only per-file module docs, shared-harness include scaffolding, and warning allowances for included helpers. Renamed suite references to the `se1_shell_*` family and path references to the applicable split file or shared harness.

## Verification

- Reference search before rename covered workflows, scripts, Cargo manifests, docs and source. No `.github/`, `scripts/`, or Cargo manifest references to `se1_shell` existed. Archived records were preserved unchanged.
- Test inventory before: `cargo test --locked --manifest-path ai/Cargo.toml --test se1_shell -- --list` reported `94 tests, 0 benchmarks`. Saved sorted test names: 94.
- Test inventory after: listed all 16 new targets; 94 test names; sorted `diff` against before inventory is empty.
- Before run: `cargo test --locked --manifest-path ai/Cargo.toml --test se1_shell` -> exit 0; 94 passed, 0 failed, 0 ignored (35.39 s). Helper child reported 1 passed, 93 filtered.
- After run: all 16 new targets in one locked cargo test invocation -> exit 0; aggregate top-level counts 8+5+6+5+3+6+15+9+5+7+10+4+5+2+2+2 = 94 passed, 0 failed, 0 ignored. Custody helper child reported 1 passed, 4 filtered as before.
- Code-move check: all 1157 original assertion lines occur unchanged in the split files; all original non-blank lines are present except the section-divider comment `// ---- 17. SE1-C2 regressions (B2-P, B3-S, B1-C) ----`. No product source (`ai/src`, `cli/src`, `tui/src`, root `src`) changed.
- `cargo check --locked --manifest-path ai/Cargo.toml --all-targets` -> exit 0; only pre-existing warnings (`ailog` unused variable, `se1_embedded_log`, `exec/windows.rs` test imports).

## Left over

N/A

## Original prompt


follow flowork.
Split ai/tests/se1_shell.rs into smaller files by behaviour. Move code only: no changes to assertions or product code. Confirm the same tests exist and pass before and after. Separate commit.
Before renaming test files, search workflows, scripts, Cargo manifests, docs and source for references. Update the live ones, leave archived records alone, and confirm the test count is unchanged.

outline:
C:/Users/ncode/scripts/gev/ai/tests/se1_shell.rs
L1-24      | use gev_ai::ailog::{AiLogger, TargetInfo};
L26-44     | fn scrub_proxy_env() {
L46-48     | fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
L50-56     | struct Stub {
L58-64     | impl Drop for Stub {
L66-68     | fn start_stub(script: Vec<String>) -> Stub {
L70-96     | fn start_stub_gated(
L98-143    | fn serve_request(
L145-147   | fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
L149-162   | fn sse_response(events: &[serde_json::Value]) -> String {
L164-166   | fn content_delta(text: &str) -> serde_json::Value {
L168-170   | fn usage_chunk(prompt: u64, completion: u64) -> serde_json::Value {
L172-176   | fn reply(parts: &[&str], usage: (u64, u64)) -> String {
L178-180   | fn reply_one(text: &str) -> String {
L182-194   | fn checkpoint_setup_replies() -> Vec<String> {
L196-204   | fn drive_checkpoint_setup(session: &mut Session, cfg: &AiConfig) {
L206-208   | struct TempDir(gev_ai::temp::TestDir);
L210-214   | impl TempDir {
L216-226   | fn load_stub_config(dir: &TempDir, base_url: &str) -> AiConfig {
L228-232   | fn config(dir: &TempDir, base_url: &str, shell: bool) -> AiConfig {
L234-240   | fn shell_file(dir: &TempDir) -> PathBuf {
L242-265   | fn scope(dir: &TempDir, exe: PathBuf) -> ExecScope {
L267-272   | fn make_logger(tmp: &TempDir) -> Arc<AiLogger> {
L274-290   | fn shell_session(
L292-297   | fn pending(session: &Session, cfg: &AiConfig, question: &str) -> Vec<ChatMessage> {
L299-305   | fn document_target() -> TargetInfo {
L307-314   | fn send(
L316-318   | fn legacy_shell_text(body: &str) -> String {
L320-331   | fn shell_json(command: &str, cwd: Option<&str>, timeout_s: Option<u64>) -> String {
L333-338   | fn native_call(index: usize, id: &str, arguments: &str) -> serde_json::Value {
L340-348   | fn tool_reply(calls: &[serde_json::Value], commentary: &str, usage: (u64, u64)) -> String {
L350-352   | fn reply_shell(args: &str) -> String {
L354-451   | fn native_batch_drains_in_order_before_one_follow_up() {
L453-516   | fn native_cancellation_discards_the_batch_and_records_unstarted_siblings() {
L518-536   | fn drive_until_within(
L538-543   | fn drive_until(
L545-551   | fn wait_turn_end_within(session: &mut Session, timeout: Duration) -> Vec<Outcome> {
L553-555   | fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
L557-584   | fn wait_dispatch(
L586-590   | fn gate_worker(session: &mut Session) -> std::sync::mpsc::Sender<()> {
L592-595   | fn events(logger: &AiLogger) -> Vec<serde_json::Value> {
L597-602   | fn parse_events(text: &str) -> Vec<serde_json::Value> {
L604-609   | fn events_of<'a>(
L611-622   | fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
L624-633   | fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
L635-646   | fn observations(session: &Session) -> Vec<&str> {
L648-697   | fn se1_disabled_shell_reply_is_final_text_and_prompt_unchanged() {
L699-756   | fn se1_f_capability_snapshot_survives_profile_edit_and_next_turn_uses_fresh_config() {
L758-810   | fn se1_logger_absence_changes_nothing_about_result_delivery() {
L812-850   | fn enabled_without_executor_advertises_and_reports_tool_error() {
L852-907   | fn se1_strict_grammar_malformed_attempts_run_nothing_and_record() {
L909-989   | fn retired_shell_and_need_text_are_inert() {
L991-1001  | fn historical_denial_is_readable_as_json() {
L1003-1097 | fn se1_dispatch_prepares_exact_request_and_hides_environment() {
L1099-1132 | fn stale_id_cannot_cancel_repeated_dispatch() {
L1134-1175 | fn se1_missing_executable_spawn_fails() {
L1177-1225 | fn se1_same_command_two_responses_two_executions_two_origins() {
L1227-1312 | fn se1_cancellation_during_blocking_execute_and_precancelled_control() {
L1314-1320 | struct FlagExecutor {
L1322-1355 | impl ShellExecutor for FlagExecutor {
L1357-1430 | fn se1_drop_custody_transfers_and_joiner_records_end_with_and_without_logger() {
L1432-1463 | fn native_attempts_and_rounds_continue_past_the_retired_limits() {
L1465-1479 | fn big_excerpt() -> OutputExcerpt {
L1481-1530 | fn native_inline_results_continue_past_the_retired_observation_limit() {
L1532-1554 | fn b2_retire_before_consuming_provider_done_never_dispatches() {
L1556-1573 | fn b2_waiter_launch_refuses_before_execution_and_has_no_hold() {
L1575-1605 | fn b2_id_cancel_before_or_after_exit_and_expiry_preserves_the_winner() {
L1607-1664 | fn b2_queued_result_does_not_join_in_poll_and_has_one_retirement_owner() {
L1666-1706 | fn se1_malformed_and_refused_attempts_count_together() {
L1708-1870 | fn se1_result_observations_cover_variants_cleanup_counts_and_inert_delimiters() {
L1872-1877 | struct SecondExecutor {
L1879-1921 | impl ShellExecutor for SecondExecutor {
L1923-1952 | fn run_substitution_flow(executor: Arc<dyn ShellExecutor>, output_marker: &str) {
L1954-1983 | fn se1_executor_substitution_runs_the_same_session_flow() {
L1985-1990 | struct OrderCheckingExecutor {
L1992-2033 | impl ShellExecutor for OrderCheckingExecutor {
L2035-2121 | fn se1_recording_start_before_execute_end_after_and_secret_scrubbed() {
L2123-2178 | fn se1_shell_off_logs_keep_the_pre_se1_shape() {
L2180-2255 | fn se1_b1_send_while_execution_live_is_refused_without_mutating_active_turn() {
L2257-2415 | fn se1_b2_credential_shaped_output_is_raw_across_session_surfaces() {
L2417-2419 | struct RecordingSink {
L2421-2425 | impl ExecutionSink for RecordingSink {
L2427-2485 | fn se1_b2_truncated_excerpt_is_delivered_raw_without_withholding() {
L2487-2526 | fn se1_b2_collector_truncated_excerpt_is_delivered_raw() {
L2528-2568 | fn se1_live_attachment_replacement_is_refused() {
L2570      | struct BadMetadataExecutor;
L2572-2613 | impl ShellExecutor for BadMetadataExecutor {
L2615-2679 | fn se1_session_owns_identity_clamp_and_enforces_output_limits() {
L2681-2723 | fn se1_cli_command_host_prompt_stays_generation_only() {
L2725-2742 | fn text_result(id: ExecutionId, outcome: ExecOutcome, text: &str) -> ExecResult {
L2744-2749 | enum CustodyMode {
L2751-2760 | struct CustodyExecutor {
L2762-2775 | impl CustodyExecutor {
L2777-2844 | impl ShellExecutor for CustodyExecutor {
L2846-2925 | fn se1_b1c_reset_custody_blocks_new_turn_until_joined() {
L2927-2976 | fn se1_b1c_cancel_turn_slow_cleanup_blocks_until_joined() {
L2978-3042 | fn se1_b1c_cleanup_violation_keeps_barrier_and_reports_failure() {
L3044-3051 | fn attested_snap(text: &str, truncated: bool, _boundary_safe_redaction: bool) -> OutputSnapshot {
L3053-3122 | fn se1_b2p_progress_snapshots_are_raw_independently_sanitised_snapshots() {
L3124-3128 | struct GateProgressExecutor {
L3130-3168 | impl ShellExecutor for GateProgressExecutor {
L3170-3207 | fn se1_b2p_late_registered_secret_does_not_redact_progress_or_output() {
L3209-3222 | fn truncated_excerpt(text: &str, _boundary_safe_redaction: bool) -> OutputExcerpt {
L3224-3235 | fn all_logger_text(logger: &AiLogger) -> String {
L3237-3241 | fn logger_has_secret(logger: &AiLogger, secret: &str) -> bool {
L3243-3248 | struct GatedHanaExecutor {
L3250-3294 | impl ShellExecutor for GatedHanaExecutor {
L3296-3407 | fn se1_c4_attach_logger_during_live_execution_refused_without_mutation() {
L3409-3452 | fn se1_c4_attach_logger_during_worker_start_refused() {
L3454-3490 | fn se1_c4_attach_logger_during_active_inference_refused() {
L3492-3541 | fn se1_c4_attach_logger_during_transferred_custody_refused() {
L3543-3592 | fn se1_c4_attach_logger_while_idle_preserves_registered_secrets() {
L3594-3774 | mod se2b3 {
L3776-3898 | fn logical_rounds_freeze_usage_and_transport_timing_before_redispatch() {
L3900-3938 | fn unresolved_cleanup_refuses_same_turn_without_replacing_custody() {
L3940-3967 | fn missing_scope_defaults_cwd_and_resolves_shell_at_first_use() {
L3969-4072 | fn native_context_bound_shortens_newest_batch_and_keeps_later_sends_available() {
L4074-4189 | fn native_context_bound_replaces_old_tool_results_with_saved_path() {
L4191-4249 | fn native_context_bound_drops_oldest_complete_exchanges_on_send() {
L4251-4270 | fn native_context_bound_refusal_does_not_block_later_sends() {
L4272-4340 | fn native_cleanup_failed_sibling_does_not_stop_its_batch_peer() {
L4342-4391 | fn native_replay_route_change_dispatches_next_request() {
L4393-4399 | struct OutputScript {
L4401-4407 | struct CollectorExecutor {
L4409-4429 | impl CollectorExecutor {
L4431-4475 | impl ShellExecutor for CollectorExecutor {
L4477-4483 | fn output_script(outcome: ExecOutcome, chunks: &[&str]) -> OutputScript {
L4485-4489 | fn file_lines(count: usize) -> String {
L4491-4495 | fn artifact_path_from(observation: &str) -> Option<PathBuf> {
L4497-4549 | fn nt1_step4_overflow_spools_and_reports_exact_ranges() {
L4551-4604 | fn nt1_step4_profile_limits_and_raw_output_apply_to_spool() {
L4606-4646 | fn nt1_step4_storage_failure_and_write_error_preserve_usable_inline() {
L4648-4689 | fn nt1_step4_partial_write_and_long_line_ranges_match_persisted_bytes() {
L4691-4779 | fn nt1_step4_quota_file_limit_deadline_and_cleanup() {
L4781-4785 | struct PausedCollectorExecutor {
L4787-4822 | impl ShellExecutor for PausedCollectorExecutor {
L4824-4868 | fn nt1_step4_late_secret_registration_keeps_inline_and_artifact_raw() {
L4870-4980 | fn nt1_step4_utf8_cap_newline_ranges_and_partial_writes_are_exact() {
L4982-5088 | fn nt1_step4_file_limit_cancel_and_drop_lifecycle() {
L5090-5159 | fn start_handler_stub(
L5161-5165 | fn shell_quote_single(path: &Path) -> String {
L5167-5290 | fn nt1_step4_subsequent_native_shell_call_retrieves_advertised_omitted_output() {
L5292-5309 | fn default_timeout_is_300_seconds() {
L5311-5418 | fn shell_hands_model_inputs_to_the_os() {
L5420-5477 | fn nt1_step4_default_limits_trigger_overflow_and_raw_escaped_credential_in_file() {
L5479-5533 | fn nt1_step4_small_inline_budget_keeps_artifact_reference_and_short_secret_raw() {
L5535-5545 | struct ProbeExecutor {
L5547-5568 | impl ProbeExecutor {
L5570-5601 | impl ShellExecutor for ProbeExecutor {
L5603-5616 | fn batch_reply(commands: &[String]) -> String {
L5618-5622 | fn wait_hold_cleared(session: &mut Session) {
L5624-5749 | fn parallel_batch_executes_concurrently_and_preserves_invocation_order() {
L5751-5798 | fn parallel_sibling_failure_is_isolated() {
L5800-5879 | fn parallel_over_limit_batches_queue_and_complete_before_one_redispatch() {
L5881-5914 | fn parallel_limit_one_runs_each_call_strictly_sequentially() {
L5916-5958 | fn parallel_cancel_running_and_queued_terminates_under_custody() {
L5960-5992 | fn parallel_cancel_admitted_not_launched_never_calls_executor() {
L5994-6030 | fn parallel_cancel_finished_but_unsettled_keeps_one_result_and_proves_termination() {
L6032-6076 | fn parallel_cancel_completed_but_uncommitted_keeps_single_result_per_call() {
L6078-6083 | struct CapacityExecutor {
L6085-6094 | impl CapacityExecutor {
L6096-6136 | impl ShellExecutor for CapacityExecutor {
L6138-6200 | fn parallel_full_registry_queues_while_batch_runs_and_errors_when_idle() {
L6202-6228 | fn assert_real_platform_batch(session: &mut Session, cfg: &AiConfig, stub: &Stub) {
L6230-6278 | fn real_platform_executor_runs_batch_siblings_concurrently_and_settles_custody() {
L6280-6359 | fn nt6_part2_concurrent_artifacts_count_actual_bytes_without_starvation() {
L6361-6435 | fn nt6_part2_actual_file_limit_caps_concurrent_artifacts_and_states_omission() {
L6437-6526 | fn nt6_part2_concurrent_writers_cannot_exceed_session_quota() {
L6528-6585 | fn nt6_part2_poll_path_does_not_block_on_writer_settlement() {
L6587-6643 | fn nt6_part3_live_dispatches_lists_each_running_batch_command() {
L6645-6689 | fn nt6_part3_execution_output_events_carry_execution_identity() {
L6691-6709 | fn large_output_excerpt(prefix: &str, bytes: usize) -> gev_ai::exec::OutputExcerpt {
L6711-6833 | fn nt6_part3_trimming_preserves_every_batch_result_entry() {
L6835-6845 | fn git_available() -> bool {
L6847-6857 | fn git_ok(dir: &Path, args: &[&str]) -> bool {
L6859-6865 | fn init_git_repo(dir: &Path) {
L6867-6870 | fn commit_git_repo(dir: &Path, message: &str) {
L6872-6875 | struct FileTrackingExecutor {
L6877-6883 | impl FileTrackingExecutor {
L6885-6923 | impl ShellExecutor for FileTrackingExecutor {
L6925-6940 | fn file_changes(
L6942-7013 | fn file_tracking_batch_reports_created_modified_deleted_files_and_logs_event() {
L7015-7069 | fn file_tracking_parallel_batch_is_one_combined_delta() {
L7071-7109 | fn file_tracking_pre_dirtied_file_contributes_only_batch_delta() {
L7111-7148 | fn file_tracking_binary_file_is_counted_without_line_counts() {
L7150-7182 | fn file_tracking_non_repository_produces_no_outcome_and_no_error() {
L7184-7210 | fn file_tracking_unchanged_worktree_produces_no_outcome_or_log_event() {
L7212-7219 | fn reply_with_usage(text: &str, usage: serde_json::Value) -> String {
L7221-7233 | fn tool_reply_with_usage(
L7235-7243 | fn turn_summaries(outcomes: &[Outcome]) -> Vec<gev_ai::session::TurnSummary> {
L7245-7314 | fn turn_summary_combines_two_rounds_and_tool_counts_without_recording() {
L7316-7382 | fn turn_summary_second_turn_starts_from_zero() {
L7384-7502 | fn old_result_stub_scenario(name: &str, window: Option<u64>) {
L7504-7507 | fn native_context_bound_stubs_oldest_result_with_no_window_before_any_segment() {
L7509-7515 | fn native_context_bound_stubs_oldest_result_with_unactivated_window() {
