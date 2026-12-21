# SE2-D1 — Mechanical Test Separation

- Agent: Pi
- Started: 2026-12-21T14:58:00+08:00
- Completed: 2026-12-21T15:13:43+08:00

## Report

- Outcome: done. D1.1 and D1.2 are implemented on `refactor/se2-d1-test-separation` (unmerged), branch point `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`, implementation revision `a1fcdd46a8592c9b8f60136d3895773262c382b3`; task archive is the closing commit.
- What changed:
  - Moved Windows test seams (`ai/src/exec/windows/test_seams.rs`), Windows test fixture support (`ai/src/exec/windows/test_fixture_support.rs`), the Windows inline test module (`ai/src/exec/windows/tests/{mod,support,ownership,prelaunch,supervision,emergency}.rs`), and transport inline tests (`ai/src/exec/windows/transport/tests.rs`). Existing `windows/tests/{joint,registered,stability,transport}.rs` and `reader/tests.rs` stayed at their exact paths.
  - Moved custody inline tests to `ai/src/exec/custody/tests/{mod,support,lifecycle,panics,deposits}.rs`, Unix inline tests to the single file `ai/src/exec/unix/tests.rs`, and exec-root inline tests to the single file `ai/src/exec/tests.rs`.
  - Production function/type bodies are unchanged; production source files only replaced inline `mod tests` (and Windows seam modules) with `#[cfg(test)]` file declarations. Unconditional `custody::test_seams` and `unix::test_seams` remain in place.
- How: mechanical extraction with module-relative test wiring only; verified per-item normalized equivalence and exact production-file diffs; targeted native Windows and native ext4 WSL tests at D1.1/D1.2 and broader affected suites/all-target checks at the D1 boundary.
- Verification: Windows lib inventory before/after both 569 tests (99 path-only changes, all function names preserved); Windows D1 boundary broad `exec::windows::` 149 passed (excluding `warmed_mixed_resource_stability` locally), custody 36, exec 11, `se1_shell` 46, `se2b3_windows` 4; direct self-spawn body checks passed; Unix ext4 WSL all-target check passed, exec 11, custody 36, Unix 22, `se1_shell` 44, `se2b3_windows` 0; Windows all-target check passed; `git diff --check` passed.
- Left over: `warmed_mixed_resource_stability` was intentionally excluded from repeated local broad verification per approved amendment while preserved for normal final CI; no remote CI was dispatched or polled; branch is unmerged; D2/D3 are not started. Unix checks used a native ext4 WSL worktree `/home/blacketherjojo/src/gev-d1` sharing the persistent native target because `/home/blacketherjojo/src/gev` had unrelated pre-existing uncommitted changes that were left untouched. Final combined D1–D3 CI and release packaging remain later gates.

## Revisions

- Accepted production implementation: `9e7f063`
- Accepted and CI-verified production/test content: `2d9e360`
- SE2 documentation closeout: `40e6737`
- D1 branch-point revision: `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`
- D1.1 implementation commit: `7f5f36a66fcd964b9857e4d9e08a6a2be6c038e1`
- D1.2 implementation revision: `a1fcdd46a8592c9b8f60136d3895773262c382b3`
- D1 branch: `refactor/se2-d1-test-separation`

## Baseline and plan amendments

- Verified local HEAD and `origin/shell-execution` both `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`; working tree clean. `git diff --stat 2d9e360..d41ea63` touches only `AGENTS.md`, `MAP.md` and archived/closeout task records (documentation-only).
- Created `refactor/se2-d1-test-separation` from `d41ea63`.
- Updated external `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md` in place for the five approved amendments: branch point `d41ea63` vs accepted code `2d9e360`; equivalence normalization allowance; single-file `exec/tests.rs` and `exec/unix/tests.rs`; verification dedup and local `warmed_mixed_resource_stability` skip; final CI dispatch by pushed branch + headSha verification and both full CI/release packaging required for combined D1–D3 acceptance with no intermediate packaging.

## Checkpoints

### D1.1 — Windows test-only extraction (`7f5f36a`)

- Added `test_seams.rs`, `test_fixture_support.rs`, `windows/tests/{mod,support,ownership,prelaunch,supervision,emergency}.rs`, `windows/transport/tests.rs`; modified `windows.rs` and `windows/transport.rs` declarations only.
- Preserved existing child files and exact paths; 63 moved inline Windows tests gained grouping modules; `panic_cleanup_helper_body` and `restrictive_parent_helper_body` stayed at `exec::windows::tests::<name>`.

### D1.2 — Custody, Unix and exec-root test-only extraction (`a1fcdd4`)

- Added custody grouped tests, `unix/tests.rs` and `exec/tests.rs`; modified `custody.rs`, `unix.rs`, `exec/mod.rs` declarations only.
- 36 custody tests gained grouping modules; all Unix and exec-root test module paths/names stayed unchanged.

## Moved-file inventory

New files:

- `ai/src/exec/tests.rs`
- `ai/src/exec/unix/tests.rs`
- `ai/src/exec/custody/tests/{mod,support,lifecycle,panics,deposits}.rs`
- `ai/src/exec/windows/test_seams.rs`
- `ai/src/exec/windows/test_fixture_support.rs`
- `ai/src/exec/windows/tests/{mod,support,ownership,prelaunch,supervision,emergency}.rs`
- `ai/src/exec/windows/transport/tests.rs`

Modified files:

- `ai/src/exec/mod.rs`, `ai/src/exec/custody.rs`, `ai/src/exec/unix.rs`, `ai/src/exec/windows.rs`, `ai/src/exec/windows/transport.rs` (inline test/seam modules replaced by declarations only)
- `ai/src/exec/windows/tests/mod.rs` (new file replacing inline module)
- task record only in closing commit

## Before/after source sizes

| File | Before | After |
|---|---:|---:|
| `ai/src/exec/mod.rs` | 2354 | 1925 |
| `ai/src/exec/tests.rs` | 0 | 428 |
| `ai/src/exec/custody.rs` | 5774 | 2794 |
| `ai/src/exec/custody/tests/mod.rs` | 0 | 11 |
| `ai/src/exec/custody/tests/support.rs` | 0 | 719 |
| `ai/src/exec/custody/tests/lifecycle.rs` | 0 | 624 |
| `ai/src/exec/custody/tests/panics.rs` | 0 | 531 |
| `ai/src/exec/custody/tests/deposits.rs` | 0 | 1105 |
| `ai/src/exec/unix.rs` | 3928 | 3052 |
| `ai/src/exec/unix/tests.rs` | 0 | 875 |
| `ai/src/exec/windows.rs` | 7950 | 3528 |
| `ai/src/exec/windows/test_seams.rs` | 0 | 570 |
| `ai/src/exec/windows/test_fixture_support.rs` | 0 | 95 |
| `ai/src/exec/windows/tests/mod.rs` | 0 | 211 |
| `ai/src/exec/windows/tests/support.rs` | 0 | 739 |
| `ai/src/exec/windows/tests/ownership.rs` | 0 | 656 |
| `ai/src/exec/windows/tests/prelaunch.rs` | 0 | 451 |
| `ai/src/exec/windows/tests/supervision.rs` | 0 | 1089 |
| `ai/src/exec/windows/tests/emergency.rs` | 0 | 624 |
| `ai/src/exec/windows/transport.rs` | 1451 | 1086 |
| `ai/src/exec/windows/transport/tests.rs` | 0 | 364 |
| **Total** | **21457** | **21477** |

Existing `windows/tests/{joint,registered,stability,transport}.rs`, `windows/reader/tests.rs`, `windows/combined.rs`, `reader.rs`, `collector.rs`, `unix_shell.rs`, `mock.rs` were unchanged.

## Mechanical equivalence evidence

Method: a parser extracted every top-level item from `d41ea63` and from the new files. Whole moved module bodies were dedented by 4 spaces without touching literal interiors and compared byte-for-byte; split items were compared byte-for-byte after normalizing only approved indentation, the three necessary module-relative path changes and test-support visibility wiring. Canonical per-item SHA-256 hashes were computed and aggregated per destination. Production-file equivalence was checked by reconstructing each base file with only its inline test/seam module replaced by the declaration and comparing to the new file.

Results (all passed, no mismatches):

- Whole bodies exact after literal-preserving dedent: `exec/tests.rs` SHA-256 `03fd65e069b44f95` (16814 bytes); `exec/unix/tests.rs` `2f1775831448557f` (32533); `windows/transport/tests.rs` `c592020a6e326c56` (13705); `windows/test_seams.rs` `7dc68ca61ec2df9a` (19788); `windows/test_fixture_support.rs` `205f22dccf4d8201` (2689).
- Item groups (concatenated canonical per-item hash digest): Windows support 43 items `0ec99c48180087b9`; ownership 20 items `5f81c0c6c11e409f`; prelaunch 9 `67d11d3c6b3251c9`; supervision 23 `7dec082371dbb894`; emergency 12 `69d3f53c59b9ba3e`; custody support 21 `970139c5e7770f33`; lifecycle 12 `d3bd05603446b0b6`; panics 10 `2abfbb129e4c08ae`; deposits 14 `c776c60bb5dfac11`.
- Windows `tests/mod.rs` stayed helper items: `panic_cleanup_helper_body` `32f7f1b4beaa0315`, `restrictive_parent_helper_body` `e2ecef23440f9e55`, `create_parent_limit_one_job` `f2748e45eabc280a`; 19 import items exact; custody 4 import items exact.
- `HELPER_SOURCE` raw string literal content exact: SHA-256 `ccf4d56e946a8f19`, 6931 bytes; no changes to fixture synchronization, assertions, cfg gates or test literals.
- Production files `mod.rs`, `custody.rs`, `unix.rs`, `windows.rs`, `windows/transport.rs` differ from `d41ea63` only by replacing inline modules with file declarations; all production function/type bodies byte-identical.

## Non-move changes (complete accounting)

- Module declarations: `windows.rs` inline `test_seams`, `test_fixture_support`, `tests` -> `#[cfg(test)]` file declarations preserving `pub(crate)`; `windows/transport.rs`, `custody.rs`, `unix.rs`, `exec/mod.rs` inline `tests` -> `#[cfg(test)] mod tests;`; `windows/tests/mod.rs` keeps existing four child declarations and adds private `mod support; mod ownership; mod prelaunch; mod supervision; mod emergency;`; `custody/tests/mod.rs` adds private `mod support; mod lifecycle; mod panics; mod deposits;`.
- Imports/re-exports: new `use super::*;` headers in all new support/group files; `windows/tests/mod.rs` retains original imports and adds `use support::*;` plus `pub(super) use support::{create_pipe_pair, fixture_guard, run_pipe_writer, with_pipe_client};` preserving reader paths; `custody/tests/mod.rs` retains original imports and adds `use support::*;`.
- Visibility (test-only): moved Windows support items made `pub(super)` for sibling test-module access; the five originally reader-facing items (`create_pipe_pair`, `with_pipe_client`, `run_pipe_writer`, `FixtureGuard`, `fixture_guard`) use `pub(in crate::exec::windows)` to preserve their effective visibility from the deeper support module; `TestProcess::handle` and inherent methods `open`/`raw`/`is_alive`/`wait_signaled` made `pub(super)`. Moved custody support items and inherent methods made `pub(super)`; `FakeLease` kept its existing `pub(super)` text (effective scope now test-only; no production use). No production item was widened.
- Necessary module-relative path normalization (3 occurrences): `super::super::CustodyPhase` -> `crate::exec::CustodyPhase` in `windows/tests/support.rs` and `windows/tests/ownership.rs`; `super::super::custody::test_seams` -> `crate::exec::custody::test_seams` in `windows/tests/ownership.rs`.
- Whitespace/indentation: moved blocks dedented 4 spaces outside literals; top-level item joins normalized blank lines; one blank line restored after the import comment in `windows/tests/mod.rs`. No literal contents changed.
- Test-name/path changes: no test renamed and no self-spawn `--exact` string changed; exact 99 old->new full test path mappings are listed below. `warmed_mixed_resource_stability` and all other self-spawn names preserved.

## Test inventory and results

Inventory: Windows lib list before `569` / after `569`; 99 tests changed only module path (36 custody + 63 Windows inline) and 470 paths are identical. All test function names preserved; exact path mappings below. Touched-module inventories: `exec::tests` 11, `custody::tests` 36, `unix::tests` 22 (Unix), `windows` inline 65 (2 helper bodies stayed in `tests/mod.rs`), Windows transport inline 11, existing Windows/reader/child files unchanged.

Windows (native):
- `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed (existing `se1_shell` unused-`Result` warnings only).
- D1.1/D1.2 targeted: ownership 20 passed; prelaunch 9; Windows transport tests 11; custody 36; exec 11; reader `native_foreign_first_client` 1; direct `panic_cleanup_helper_body` with `GEV_SE2B1B_PANIC_CLEANUP=1` 1 passed and direct `restrictive_parent_helper_body` with `GEV_SE2B1B_RESTRICTIVE_PARENT_JOB=1` 1 passed; their parent self-spawn tests also passed.
- D1 boundary broad `cargo test --lib exec::windows:: -- --skip warmed_mixed_resource_stability`: 149 passed, 0 failed, 420 filtered (includes reader/transport/joint/registered/stability; no duplicate reader/transport filters).
- D1 boundary custody 36 passed; exec 11 passed; `--test se1_shell --test se2b3_windows`: 46 and 4 passed.
- Self-spawn mechanism checks (not merely parent success): direct child bodies with `GEV_CUSTODY_CHILD` passed for `registered::facade_loss_pending_io_and_terminal_hook_panic`, `registered::facade_retains_all_diagnostics_across_eviction_recreation_and_shutdown`, and `stability::facade_workers_return_to_warm_baseline_and_shutdown_closes_admission` (1 passed each); reader foreign-client parent fixture passed (its ready/pid handshake proves child execution); helper-body direct runs above passed. `warmed_mixed_resource_stability` excluded locally per amendment and preserved unchanged for normal final CI.

Unix (native ext4 WSL worktree `/home/blacketherjojo/src/gev-d1`, persistent ext4 target `/home/blacketherjojo/src/gev/target`):
- D1.1 all-target check passed; D1.2/D1 boundary `cargo check --manifest-path ai/Cargo.toml --all-targets` passed (zero Windows module compilation; existing custody test-support dead-code warnings only).
- D1.2/D1 boundary: `exec::tests::` 11 passed, `exec::custody::tests::` 36 passed, `exec::unix::tests::` 22 passed; `--test se1_shell` 44 passed; `--test se2b3_windows` 0 passed (zero Unix tests). No failures or modified/suppressed tests.

Both platforms: `git diff --check` passed.

## Exact test path mappings (99)

```text
exec::custody::tests::abandon_observation_panic_records_abandoned_without_repeating_observe_or_extra_attempt -> exec::custody::tests::panics::abandon_observation_panic_records_abandoned_without_repeating_observe_or_extra_attempt
exec::custody::tests::admission_closure_and_reservation_are_atomic_under_shutdown_race -> exec::custody::tests::lifecycle::admission_closure_and_reservation_are_atomic_under_shutdown_race
exec::windows::tests::admission_refusal_returns_caller_owned_setup_residual -> exec::windows::tests::prelaunch::admission_refusal_returns_caller_owned_setup_residual
exec::windows::tests::ambiguous_assignment_and_resume_outcomes_retain_truthful_classification -> exec::windows::tests::supervision::ambiguous_assignment_and_resume_outcomes_retain_truthful_classification
exec::windows::tests::assignment_failure_with_intact_suspension_never_resumes_and_reclaims -> exec::windows::tests::supervision::assignment_failure_with_intact_suspension_never_resumes_and_reclaims
exec::custody::tests::b1_abandon_before_late_deposit_keeps_obligation_charged -> exec::custody::tests::deposits::b1_abandon_before_late_deposit_keeps_obligation_charged
exec::custody::tests::b2_acknowledgement_and_eviction_before_late_deposit_preserve_owner -> exec::custody::tests::deposits::b2_acknowledgement_and_eviction_before_late_deposit_preserve_owner
exec::custody::tests::b3_rollback_racing_in_flight_deposit_cannot_remove_owner -> exec::custody::tests::deposits::b3_rollback_racing_in_flight_deposit_cannot_remove_owner
exec::custody::tests::b4_repeated_late_deposits_after_empty_rollback_are_visible_and_fail_closed -> exec::custody::tests::deposits::b4_repeated_late_deposits_after_empty_rollback_are_visible_and_fail_closed
exec::custody::tests::b5_concurrent_duplicate_deposit_preserves_in_flight_owner -> exec::custody::tests::deposits::b5_concurrent_duplicate_deposit_preserves_in_flight_owner
exec::custody::tests::b5_duplicate_after_completed_transfer_is_charged_and_visible -> exec::custody::tests::deposits::b5_duplicate_after_completed_transfer_is_charged_and_visible
exec::custody::tests::b5_duplicate_residual_deposit_preserves_quarantine -> exec::custody::tests::deposits::b5_duplicate_residual_deposit_preserves_quarantine
exec::custody::tests::b5_duplicate_successful_deposit_preserves_retained_owner -> exec::custody::tests::deposits::b5_duplicate_successful_deposit_preserves_retained_owner
exec::custody::tests::b5_repeated_missing_entry_deposit_gets_separate_charged_retention -> exec::custody::tests::deposits::b5_repeated_missing_entry_deposit_gets_separate_charged_retention
exec::windows::tests::cached_settlement_observation_never_starts_an_attempt -> exec::windows::tests::ownership::cached_settlement_observation_never_starts_an_attempt
exec::windows::tests::cancellation_after_assignment_and_at_final_pre_resume_boundary_prevents_resume -> exec::windows::tests::supervision::cancellation_after_assignment_and_at_final_pre_resume_boundary_prevents_resume
exec::windows::tests::cancellation_after_creation_before_assignment_prevents_assignment_and_resume -> exec::windows::tests::supervision::cancellation_after_creation_before_assignment_prevents_assignment_and_resume
exec::windows::tests::confirmed_acquisition_unresolved_panic_deposits_actual_residual -> exec::windows::tests::emergency::confirmed_acquisition_unresolved_panic_deposits_actual_residual
exec::custody::tests::defensive_late_publication_missing_entry_never_panics_or_forgets_owner -> exec::custody::tests::deposits::defensive_late_publication_missing_entry_never_panics_or_forgets_owner
exec::custody::tests::disarming_panic_during_reclaimer_retry_quarantines_and_stops_retry -> exec::custody::tests::panics::disarming_panic_during_reclaimer_retry_quarantines_and_stops_retry
exec::custody::tests::disarming_panic_during_settle_quarantines_and_disposal_does_not_repeat_disarm -> exec::custody::tests::panics::disarming_panic_during_settle_quarantines_and_disposal_does_not_repeat_disarm
exec::custody::tests::disarming_panic_during_unwind_quarantines_actual_lease -> exec::custody::tests::panics::disarming_panic_during_unwind_quarantines_actual_lease
exec::windows::tests::disposal_recovery_after_process_proof_does_not_repeat_termination -> exec::windows::tests::emergency::disposal_recovery_after_process_proof_does_not_repeat_termination
exec::custody::tests::duplicate_dispatch_is_refused_and_no_resource_rollback_releases -> exec::custody::tests::lifecycle::duplicate_dispatch_is_refused_and_no_resource_rollback_releases
exec::custody::tests::early_ack_on_non_releasing_phase_is_ignored_until_late_ack -> exec::custody::tests::lifecycle::early_ack_on_non_releasing_phase_is_ignored_until_late_ack
exec::windows::tests::early_exit_setup_close_failure_does_not_report_complete -> exec::windows::tests::prelaunch::early_exit_setup_close_failure_does_not_report_complete
exec::windows::tests::emergency_post_proof_disposal_panic_preserves_original_and_retains_handles -> exec::windows::tests::emergency::emergency_post_proof_disposal_panic_preserves_original_and_retains_handles
exec::windows::tests::exactly_once_disposal_closes_only_once -> exec::windows::tests::ownership::exactly_once_disposal_closes_only_once
exec::windows::tests::explicit_acquisition_failure_ignores_undefined_outputs_and_rolls_back -> exec::windows::tests::ownership::explicit_acquisition_failure_ignores_undefined_outputs_and_rolls_back
exec::windows::tests::explicit_cancellation_observes_running_leader_and_reclaims_job -> exec::windows::tests::supervision::explicit_cancellation_observes_running_leader_and_reclaims_job
exec::windows::tests::explicit_invalid_handle_revalidation_prevents_stale_close -> exec::windows::tests::ownership::explicit_invalid_handle_revalidation_prevents_stale_close
exec::windows::tests::external_leader_termination_is_natural_exit_and_cleans_descendant -> exec::windows::tests::supervision::external_leader_termination_is_natural_exit_and_cleans_descendant
exec::windows::tests::fixture_teardown_cancels_and_joins_active_supervisors -> exec::windows::tests::supervision::fixture_teardown_cancels_and_joins_active_supervisors
exec::windows::tests::genuine_ownership_loss_stops_job_operations_and_is_not_retargeted -> exec::windows::tests::supervision::genuine_ownership_loss_stops_job_operations_and_is_not_retargeted
exec::windows::tests::inconclusive_revalidation_preserves_open_handle_without_retry -> exec::windows::tests::ownership::inconclusive_revalidation_preserves_open_handle_without_retry
exec::custody::tests::independent_process_and_reader_settlement_remains_valid -> exec::custody::tests::deposits::independent_process_and_reader_settlement_remains_valid
exec::custody::tests::interrupted_pending_delivery_is_quarantined_before_concurrent_abandonment -> exec::custody::tests::deposits::interrupted_pending_delivery_is_quarantined_before_concurrent_abandonment
exec::windows::tests::invalid_handle_sentinels_are_rejected_per_acquisition_api -> exec::windows::tests::ownership::invalid_handle_sentinels_are_rejected_per_acquisition_api
exec::windows::tests::job_configuration_failure_with_rejected_disposal_retains_job -> exec::windows::tests::prelaunch::job_configuration_failure_with_rejected_disposal_retains_job
exec::custody::tests::lease_transfer_failure_quarantines_and_abandonment_disposes_once -> exec::custody::tests::lifecycle::lease_transfer_failure_quarantines_and_abandonment_disposes_once
exec::windows::tests::lost_job_still_uses_unassigned_exact_leader_once -> exec::windows::tests::supervision::lost_job_still_uses_unassigned_exact_leader_once
exec::windows::tests::missing_or_empty_published_lease_cannot_release_dispatch_without_proof -> exec::windows::tests::ownership::missing_or_empty_published_lease_cannot_release_dispatch_without_proof
exec::windows::tests::native_creation_failure_with_disposal_panic_retains_residual -> exec::windows::tests::emergency::native_creation_failure_with_disposal_panic_retains_residual
exec::windows::tests::native_creation_failure_with_protected_setup_retains_custody_and_fails_cleanup -> exec::windows::tests::prelaunch::native_creation_failure_with_protected_setup_retains_custody_and_fails_cleanup
exec::windows::tests::native_exit_code_bits_include_259_and_high_bit -> exec::windows::tests::supervision::native_exit_code_bits_include_259_and_high_bit
exec::windows::tests::nested_job_member_is_terminated_by_owned_outer_job -> exec::windows::tests::supervision::nested_job_member_is_terminated_by_owned_outer_job
exec::windows::tests::normal_leader_exit_terminates_surviving_descendant_and_proves_empty_job -> exec::windows::tests::supervision::normal_leader_exit_terminates_surviving_descendant_and_proves_empty_job
exec::windows::tests::normal_process_exit_is_reclaimed_with_complete_cleanup -> exec::windows::tests::supervision::normal_process_exit_is_reclaimed_with_complete_cleanup
exec::custody::tests::observation_panic_during_settle_quarantines_actual_lease_and_publishes_failed -> exec::custody::tests::panics::observation_panic_during_settle_quarantines_actual_lease_and_publishes_failed
exec::custody::tests::observation_panic_during_unwind_quarantines_and_preserves_unknowns -> exec::custody::tests::panics::observation_panic_during_unwind_quarantines_and_preserves_unknowns
exec::custody::tests::observation_panic_preserves_unknown_facts -> exec::custody::tests::panics::observation_panic_preserves_unknown_facts
exec::custody::tests::observation_paths_do_not_run_cleanup_and_residual_ownership_is_retained -> exec::custody::tests::lifecycle::observation_paths_do_not_run_cleanup_and_residual_ownership_is_retained
exec::windows::tests::ownership_transfer_moves_resource_owner_without_copy -> exec::windows::tests::ownership::ownership_transfer_moves_resource_owner_without_copy
exec::windows::tests::panic_after_arming_before_acquisition_rolls_back_without_fabricating_ownership -> exec::windows::tests::ownership::panic_after_arming_before_acquisition_rolls_back_without_fabricating_ownership
exec::windows::tests::panic_after_confirmed_acquisition_emergency_cleanup_settles_suspended_process -> exec::windows::tests::emergency::panic_after_confirmed_acquisition_emergency_cleanup_settles_suspended_process
exec::windows::tests::panic_after_confirmed_acquisition_success_retains_handles_in_quarantine -> exec::windows::tests::ownership::panic_after_confirmed_acquisition_success_retains_handles_in_quarantine
exec::windows::tests::panic_after_publication_deposits_accountable_lease_without_closing -> exec::windows::tests::ownership::panic_after_publication_deposits_accountable_lease_without_closing
exec::windows::tests::panic_before_arming_rolls_back_without_fabricating_ownership -> exec::windows::tests::ownership::panic_before_arming_rolls_back_without_fabricating_ownership
exec::windows::tests::panic_immediately_before_native_close_retains_actual_lease_ownership -> exec::windows::tests::emergency::panic_immediately_before_native_close_retains_actual_lease_ownership
exec::custody::tests::panic_quarantine_preserves_attempts_error_and_abandon_records_before_dispose -> exec::custody::tests::panics::panic_quarantine_preserves_attempts_error_and_abandon_records_before_dispose
exec::windows::tests::parallel_fixture_isolation_serializes_interacting_fixtures -> exec::windows::tests::supervision::parallel_fixture_isolation_serializes_interacting_fixtures
exec::windows::tests::persistent_accounting_failure_paces_and_counts_authorized_final_attempt -> exec::windows::tests::supervision::persistent_accounting_failure_paces_and_counts_authorized_final_attempt
exec::windows::tests::post_publication_cleanup_panic_preserves_original_payload_and_lease -> exec::windows::tests::emergency::post_publication_cleanup_panic_preserves_original_payload_and_lease
exec::custody::tests::pre_creation_deposit_prevents_empty_reservation_rollback -> exec::custody::tests::deposits::pre_creation_deposit_prevents_empty_reservation_rollback
exec::windows::tests::prearm_panic_with_disposal_panic_preserves_original_and_residuals -> exec::windows::tests::emergency::prearm_panic_with_disposal_panic_preserves_original_and_residuals
exec::windows::tests::prelaunch_early_exits_close_supplied_standard_handles_exactly_once -> exec::windows::tests::prelaunch::prelaunch_early_exits_close_supplied_standard_handles_exactly_once
exec::windows::tests::prelaunch_panic_before_arming_closes_setup_and_rolls_back -> exec::windows::tests::prelaunch::prelaunch_panic_before_arming_closes_setup_and_rolls_back
exec::windows::tests::prelaunch_setup_ownership_transfers_once_into_armed_lease -> exec::windows::tests::prelaunch::prelaunch_setup_ownership_transfers_once_into_armed_lease
exec::windows::tests::protected_handle_close_rejection_retains_then_recovers_after_identity_check -> exec::windows::tests::ownership::protected_handle_close_rejection_retains_then_recovers_after_identity_check
exec::windows::tests::protected_job_close_failure_blocks_reclamation_and_retains_actual_handle -> exec::windows::tests::emergency::protected_job_close_failure_blocks_reclamation_and_retains_actual_handle
exec::windows::tests::protected_supplied_stdio_close_failure_blocks_completion_and_reclamation -> exec::windows::tests::emergency::protected_supplied_stdio_close_failure_blocks_completion_and_reclamation
exec::custody::tests::reclaimer_rotates_fairly_and_exits_after_settlement -> exec::custody::tests::lifecycle::reclaimer_rotates_fairly_and_exits_after_settlement
exec::windows::tests::reclaimer_startup_accounting_and_spawn_failure_rollback -> exec::windows::tests::ownership::reclaimer_startup_accounting_and_spawn_failure_rollback
exec::custody::tests::reclaimer_thread_is_single_and_handles_scripted_quarantined_disposition -> exec::custody::tests::lifecycle::reclaimer_thread_is_single_and_handles_scripted_quarantined_disposition
exec::windows::tests::recorded_abandonment_disposes_quarantined_handles_exactly_once -> exec::windows::tests::ownership::recorded_abandonment_disposes_quarantined_handles_exactly_once
exec::custody::tests::reservation_and_reclaimer_share_the_same_charge -> exec::custody::tests::lifecycle::reservation_and_reclaimer_share_the_same_charge
exec::windows::tests::reservation_rollback_when_no_resource_acquired -> exec::windows::tests::ownership::reservation_rollback_when_no_resource_acquired
exec::windows::tests::restricted_inheritance_lists_only_two_child_handles_and_closes_parent_copies -> exec::windows::tests::supervision::restricted_inheritance_lists_only_two_child_handles_and_closes_parent_copies
exec::windows::tests::restrictive_parent_job_refuses_creation_in_isolated_process -> exec::windows::tests::prelaunch::restrictive_parent_job_refuses_creation_in_isolated_process
exec::custody::tests::retained_charge_survives_report_eviction_and_concurrent_admission -> exec::custody::tests::lifecycle::retained_charge_survives_report_eviction_and_concurrent_admission
exec::windows::tests::safely_settled_resources_are_disposed_exactly_once -> exec::windows::tests::supervision::safely_settled_resources_are_disposed_exactly_once
exec::windows::tests::secondary_cleanup_panic_does_not_abort_isolated_process -> exec::windows::tests::emergency::secondary_cleanup_panic_does_not_abort_isolated_process
exec::windows::tests::setup_failure_after_reservation_deposits_residual_custody -> exec::windows::tests::prelaunch::setup_failure_after_reservation_deposits_residual_custody
exec::windows::tests::setup_panics_keep_actual_owners_on_both_sides_of_admission -> exec::windows::tests::emergency::setup_panics_keep_actual_owners_on_both_sides_of_admission
exec::windows::tests::simulated_acquisition_success_preserves_accountable_ownership -> exec::windows::tests::ownership::simulated_acquisition_success_preserves_accountable_ownership
exec::windows::tests::temp_dirs_are_uniquely_created_without_reusing_readiness -> exec::windows::tests::supervision::temp_dirs_are_uniquely_created_without_reusing_readiness
exec::custody::tests::terminal_dispose_panic_preserves_abandonment_and_retains_lease_once -> exec::custody::tests::panics::terminal_dispose_panic_preserves_abandonment_and_retains_lease_once
exec::custody::tests::terminal_publication_retention_and_acknowledgment_eviction -> exec::custody::tests::lifecycle::terminal_publication_retention_and_acknowledgment_eviction
exec::custody::tests::terminal_release_panics_keep_proven_evidence_and_retain_lease -> exec::custody::tests::panics::terminal_release_panics_keep_proven_evidence_and_retain_lease
exec::windows::tests::timeout_is_bounded_and_terminates_owned_job -> exec::windows::tests::supervision::timeout_is_bounded_and_terminates_owned_job
exec::windows::tests::transient_query_failure_does_not_suppress_job_termination_and_rechecks_proof -> exec::windows::tests::supervision::transient_query_failure_does_not_suppress_job_termination_and_rechecks_proof
exec::windows::tests::unassigned_leader_needs_independent_signal_and_exit_code -> exec::windows::tests::supervision::unassigned_leader_needs_independent_signal_and_exit_code
exec::windows::tests::unknown_acquisition_outcome_retains_entry_without_adopting_outputs -> exec::windows::tests::ownership::unknown_acquisition_outcome_retains_entry_without_adopting_outputs
exec::custody::tests::unrepresentable_shutdown_deadline_cannot_wait_forever_on_active_custody -> exec::custody::tests::lifecycle::unrepresentable_shutdown_deadline_cannot_wait_forever_on_active_custody
exec::windows::tests::unresolved_process_custody_is_retained_then_proven_by_reclaimer -> exec::windows::tests::supervision::unresolved_process_custody_is_retained_then_proven_by_reclaimer
exec::windows::tests::unresolved_resource_owner_drop_is_non_destructive -> exec::windows::tests::ownership::unresolved_resource_owner_drop_is_non_destructive
exec::custody::tests::unused_deposit_handle_does_not_charge_empty_rollback -> exec::custody::tests::deposits::unused_deposit_handle_does_not_charge_empty_rollback
exec::custody::tests::unwind_observation_uses_established_facts_and_quarantines_residual_lease -> exec::custody::tests::lifecycle::unwind_observation_uses_established_facts_and_quarantines_residual_lease
exec::windows::tests::valid_disposable_handle_acquisition_and_release -> exec::windows::tests::ownership::valid_disposable_handle_acquisition_and_release
```

## Requirements checklist

- [x] Verify clean baseline at `d41ea63`, docs-only since `2d9e360`, branch from `d41ea63`.
- [x] Read updated workflow instructions, `MAP.md` and external SE2 decomposition plan.
- [x] Apply approved plan amendments in place (branch point, equivalence normalization, simplified D1, verification dedup/stability skip, final CI branch/headSha + packaging acceptance).
- [x] Implement D1.1: Windows test seams, fixture support, inline test groups, transport tests extraction.
- [x] Implement D1.2: custody grouped tests, Unix single tests file, exec-root single tests file.
- [x] Preserve production function bodies, unconditional seams, public paths, cfg gates, fixtures/synchronization, helper source, assertions, coverage, exact self-spawn names and reader fixture imports.
- [x] No visibility widening beyond approved test/module wiring; no D2/D3/dependencies/unrelated fixes.
- [x] Record before/after test inventories and exact path mappings.
- [x] Mechanical equivalence evidence and explicit non-move accounting per checkpoint.
- [x] Targeted native Windows + ext4 WSL tests at checkpoints; broader D1 suites/all-target checks on both platforms; verify self-spawn helper execution.
- [x] `git diff --check`; archive task; commit and push unmerged; no CI dispatch/polling/D2.

## Original prompt

```text
# SE2-D1 — Mechanical Test Separation

## Baseline
Repository: `C:\Users\ncode\scripts\gev`

Branch: `shell-execution`

- Accepted production implementation: `9e7f063`
- Accepted and CI-verified production/test content: `2d9e360`
- SE2 documentation closeout: `40e6737`
- D1 branch-point revision: `d41ea63`

Verify that local HEAD and origin/shell-execution both resolve to `d41ea63`, the working tree is clean, and all changes since `2d9e360` are documentation-only.

Read the updated repository workflow instructions before implementation.

If any baseline condition fails, stop and report.

Create the D1 feature branch from `d41ea63`.

Read:

- `MAP.md`
- `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`

## Part A — Apply approved plan amendments

1. Distinguish the accepted code revision from the actual decomposition branch point. Branch from the latest consolidated documentation baseline, not directly from `2d9e360`.

2. Mechanical equivalence may normalize indentation and whitespace outside literals, necessary module-relative paths, explicitly accounted test-name strings and approved visibility changes. Preserve all other content, including raw strings, helper executable source, assertions and synchronization.

3. Simplify D1:
   - Exec-root inline tests move to `exec/tests.rs`.
   - Unix inline tests move to `exec/unix/tests.rs`.
   - Preserve their existing module paths and test names.
   - Retain the proposed Windows and custody test groupings where justified by responsibility and fixture cohesion.

4. Remove redundant verification runs. Broad Windows test filters already include reader and transport tests. Exclude `warmed_mixed_resource_stability` from repeated local broad verification, while preserving the test and normal final CI coverage.

5. Final CI dispatch uses the pushed branch name and verifies the resulting headSha. Final combined D1–D3 acceptance requires both full test CI and release packaging. No packaging runs at intermediate checkpoints.

Update the external plan in place. These amendments are approved; no further planning round is required.

## Part B — Implement D1 only

Create branch:

`refactor/se2-d1-test-separation`

Implement D1.1 and D1.2 according to the amended plan.

Move inline tests, Windows test seams and test fixtures into dedicated files.

Keep production function bodies unchanged.

Keep unconditional Unix and custody test seams in their existing locations.

Preserve existing public paths, cfg gates, fixture synchronization, helper executable source, test assertions and coverage.

Preserve exact self-spawn test names and reader fixture import paths.

Do not widen production visibility to accommodate test extraction.

No D2, D3, deferred production decomposition, new abstractions, dependency changes or unrelated corrections.

## Verification

Record before/after test inventories and exact path mappings.

Provide mechanical equivalence evidence and explicit non-move accounting for each checkpoint.

Use targeted native Windows and native ext4 WSL tests at intermediate checkpoints.

At the D1 boundary, run broader affected suites and all-target checks on both platforms.

Verify self-spawn helper execution, not merely parent-test success.

Avoid redundant test filters and historical stability campaigns.

Do not modify or suppress failing tests. Investigate unexpected failures against the accepted baseline.

Run `git diff --check`.

## Deliverable

Archive the task with:

- Exact branch-point and implementation revisions.
- Moved-file inventory.
- Before/after source sizes.
- Mechanical equivalence evidence.
- Every non-move change.
- Test inventory and results.
- Remaining limitations.

Commit and push the D1 branch unmerged.

Do not dispatch remote CI, poll workflows or start D2.

Stop for review.
```
