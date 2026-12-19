# fix-se2a3-c2-corrections-1220-0043

- Agent: pi (DeepSeek-V4.1-Flash-1214 via moyu)
- Started: 2026-12-20 00:43 +0800
- Completed: 2026-12-20 01:05 +0800
- Branch: `se2a3-unix-integration-custody`
- Accepted baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`
- C1 implementation: `171477c972fd49ef1afe210190c6ceac438a084a`
- C1 task-only tip: `bb677df1ec8eae6debfb2a15e02fe4bfa5a41e40`
- **C2 implementation revision: `dd5aab55980e8ccf40fdef7758b8cac3635785f2`**
  (superseded on tip only by this task record tail)

## Report

- Outcome: **done (targeted corrective implementation)**, locally verified,
  committed and pushed **UNMERGED** for targeted independent Hana re-evaluation.
  Not declared independently accepted; no production host enablement.
- What changed: N1 holder-acknowledgment/eviction semantics and watch cleanup;
  N2 explicit recorded Session-side unconfirmed-custody escape and Session-wide
  shutdown reporting; N3 byte-wise `/proc/<pid>/stat` parsing; N4 distinct
  terminal read-error capture state; P4 truthful settled status with separate
  historical error; P5 overflow-safe shutdown deadline; Windows byte-safe
  `BASH_FUNC_*%%` matching; stale executor/watch reference clearing; logger
  attach custody refresh; stale registered-Drop doc removal; stronger
  assertions and attempt-count semantics docs; obligations/host-gate update.
- How: terminal reports start holder-unobserved and only `acknowledge` marks
  them observed; watches/session clear settled held state; unconfirmed custody
  is represented by a session-side synthetic report (`CustodyId(0)` reserved)
  that keeps the barrier fail-closed until explicit `Session::abandon_custody`
  records `Abandoned` with `resources_not_reclaimed: true`; shutdown merges
  executor-local results with Session outstanding state; `/proc` parsing works
  on bytes; `OutputReader` carries `capture_failed` independently of `eof` and
  takeable error text; cleanup preserves transient errors on `OwnedProcess`
  only after confirmed settlement.
- Verification: Hana's independent probes **7/7 pass** at the corrected code
  (compile 4.83 s, execution 10.04 s). Focused matrix **551 passed / 0 failed**
  (`--lib` 412, `se1_shell` 44, `se2a1_unix` 17, `se2a1_unix_probes` 5,
  `se2a1_unix_reclamation` 5, `se2a2_unix` 18, `se2a3_unix` 50); consolidated
  `cargo test --manifest-path ai/Cargo.toml --all-targets` **591 passed / 0
  failed / 1 ignored** (compile 14.03 s, execution 96.92 s sum). Separate
  focused timings below. `git diff --check` clean.
- CI: dispatched at exact implementation SHA
  `dd5aab55980e8ccf40fdef7758b8cac3635785f2` (branch ref while tip was
  exactly that SHA): `scope=unix-dev` run **50514888051** and `scope=full`
  run **50514891878** — queued/in-progress at submission; polling stopped,
  outcomes UNVERIFIED here.
- Left over: targeted Hana re-evaluation; CI outcomes unverified here; deferred
  host gates below. No SE2b work, no production host enablement, no background
  jobs, no dynamic deadline extension, no new dependencies, no automatic
  abandonment.

## Original prompt (verbatim)

before you start, follow AGENTS.md, create the task record (in gev repo not wsl root and stage the untracked task files) for this session and log the log start time before you do anything else

# SE2a.3-C2 — Targeted Corrective Implementation

Resolve the residual defects identified by Hana in SE2A3-C1-E1.

This is a targeted correction of the accepted architectural direction, not a redesign.

## Repository and references (ask you can find the files)

- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `se2a3-unix-integration-custody`
- C1 implementation: `171477c972fd49ef1afe210190c6ceac438a084a`
- Current task-only tip: `bb677df1ec8eae6debfb2a15e02fe4bfa5a41e40`
- Accepted baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`

References:

- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md`
"C:\Users\ncode\Downloads\SE2A3-C1-E1-EVALUATION-HANA\SE2A3-C1-E1-EVALUATION-HANA.md"
- Hana's `se2a3_c1_eval_probes.rs` and accompanying probe logs, in the same folder.
- `tasks/archive/fix-se2a3-c1-corrections-1219-2311.md`
- `tasks/archive/feat-se2a3-unix-integration-1219-1824.md`
- `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
- `tasks/archive/docs-se2a2-consolidation-1219-1402.md`

Verify revision and reference locations. Reuse the persistent native Linux checkout and Cargo cache.

## 1. Mandatory corrections

### N1 — Acknowledgment and eviction

Make acknowledged settlement irreversible from the barrier holder's perspective.

- A released custody watch must never become outstanding again because its registry report was subsequently evicted.
- Clear settled Session watches and stale associated executor references.
- Distinguish producer completion from holder acknowledgment.
- Neither inline reclamation nor abandonment may mark recovery-bearing evidence as holder-observed.
- Retain evidence until the relevant holder has consumed it.
- Preserve bounded retention and pre-fork admission backpressure.

Convert Hana's P1, P6 and P7 probes into passing correctness regressions at capacity 1.

### N2 — Unconfirmed custody escape

Provide an explicit, recorded escape for unconfirmed custody when no registry entry can be recovered.

Preserve fail-closed behaviour before explicit abandonment.

Do not infer that absence of a registry entry proves absence of a process.

Any Session-side abandonment must:

- Identify the affected dispatch.
- Record that reclamation was not confirmed.
- Preserve the distinction between abandonment and successful reclamation.
- Require explicit invocation.
- Release the corresponding barrier only after recording the transition.

Session-facing shutdown reporting must not claim that all custody is resolved while an unconfirmed barrier remains. Distinguish executor-local shutdown results from Session-wide custody state where necessary.

Cover panic before registration, panic after registration, reset, repeated abandonment and subsequent dispatch.

Convert Hana's P2 probe.

### N3 — Linux process enumeration

Read `/proc/<pid>/stat` as bytes.

Parse the required fields without requiring UTF-8 decoding of the process name.

Preserve fail-closed handling of genuine read errors, malformed required fields and enumeration uncertainty.

Only established disappearance cases may be skipped.

Convert Hana's P3 probe or provide an equivalent deterministic fake-proc-root regression.

### N4 — Stream capture terminal state

Separate clean EOF from read failure.

A read error occurring before final drain must remain observable as `ReadError`, with incomplete capture and appropriate lower-bound accounting.

Taking or reporting an error must not erase the capture state.

Add deterministic error-before-final-drain staging. Preserve existing direct final-drain tests.

## 2. Small associated corrections

Address the following without expanding the architecture:

- P4: transient cleanup errors must not falsely report resources as unreclaimed after confirmed settlement. Preserve historical error information separately from final resource status.
- P5: prevent shutdown deadline overflow.
- Make Windows BASH exported-function name matching safe across non-ASCII byte boundaries.
- Clear stale executor references after transferred custody settles.
- Refresh custody state before logger attachment refusal.
- Remove stale documentation describing the eliminated registered Drop fallback.
- Replace tautological or materially weak assertions identified by Hana.

Document actual attempt-count semantics and ensure reported values match those semantics.

## 3. Explicit scope decisions

Preserve the following decisions:

- Progress snapshots are coalesced hints, not a complete output stream.
- Small outputs need not generate progress snapshots; final output remains authoritative.
- No automatic abandonment.
- No production host enablement.
- No SE2b implementation.
- No background jobs or dynamic deadline extension.
- No new dependencies.
- Host-wide descriptor isolation and foreign-reaper exclusion remain host enablement gates.
- Production recording of stream and structured cleanup-failure fields remains an SE3 requirement.

Permanent registry/reclaimer retention after irrecoverable custody failure and loss of all external handles is a known limitation, not permission to silently discard custody. Document the limitation and the required host ownership policy before enablement.

Do not introduce a new lifecycle architecture merely to resolve this deferred limitation.

## 4. Verification

Use Hana's independent probes as the primary regression targets.

Run targeted tests first, followed by the consolidated focused matrix and affected AI suite.

Preserve all C1 corrections and accepted SE1/SE2a.1/SE2a.2 behaviour.

Do not weaken existing assertions to accommodate incorrect behaviour.

Dispatch unix-dev and full CI at the final locally verified implementation SHA only. Record run IDs and stop polling.

## 5. Deliverables

- Exact implementation SHA.
- N1–N4 closure table with code references and regression evidence.
- P1–P7 probe disposition.
- Associated correction results.
- Updated deferred limitations and host gates.
- Local verification with separate compilation and execution timings.
- CI run IDs.
- Flowork task record.

Push the corrected candidate unmerged.

Do not declare independent acceptance. Return for targeted Hana evaluation.

## Requirements checklist

- [x] N1 acknowledgment and eviction (P1, P6, P7 at capacity 1)
- [x] N2 unconfirmed custody escape (P2, panic before/after registration, reset, repeated abandonment, subsequent dispatch)
- [x] N3 Linux process enumeration byte-safe (P3 or fake-proc-root regression)
- [x] N4 stream capture terminal state error-before-final-drain
- [x] P4 cleanup errors vs final resource status
- [x] P5 shutdown deadline overflow
- [x] Windows BASH exported-function name matching non-ASCII safe
- [x] Clear stale executor references after transferred custody settles
- [x] Refresh custody state before logger attachment refusal
- [x] Remove stale docs describing eliminated registered Drop fallback
- [x] Replace tautological/weak assertions
- [x] Document actual attempt-count semantics and ensure reported values match
- [x] Preserve scope decisions; document permanent retention limitation and host ownership policy
- [x] Targeted tests, consolidated focused matrix, affected AI suite
- [x] Dispatch unix-dev and full CI at final verified SHA; record IDs and stop polling
- [x] Push corrected candidate unmerged; return for Hana evaluation

## N1–N4 closure table

| Item | Code references | Regression evidence |
|---|---|---|
| N1 holder acknowledgment is the only observed transition | `ai/src/exec/unix.rs`: `EntryState.holder_observed` (`~1085`), `reserve` eviction predicate (`~1320`), `acknowledge` (`1551`), `mark_reclaimed` (`1658`), `finish_unwound` (`1559`), `try_direct_abandon`/reclaimer abandon/`reclaim_abandon` (`2130`) no longer set observation; `ai/src/exec/mod.rs`: `CustodyWatch::outstanding` (`1699`) acks+clears held, `custody_report` (`1762`), joiner ack on clean consumed result; `ai/src/session.rs`: `refresh_custody_hold` (`1442`) clears settled watch, `poll_execution_result` acks consumed clean inline report | Converted P1 `watch_ack_then_evict_does_not_resurrect_session_barrier`; P6 `abandoned_report_retained_until_holder_acknowledges`; P7 `panic_after_reclaimed_recovery_evidence_retained_until_ack`; updated `terminal_report_retained_until_acknowledged_and_evicts_only_after` (backpressure + selective ack); all at capacity 1 |
| N2 explicit recorded unconfirmed escape | `ai/src/session.rs`: `UnconfirmedCustody` (`640`) with execution/dispatch/start, `unconfirmed_pending_report`/`unconfirmed_abandonment_report`, `custody_status` (`2431`), `outstanding_custody` (`2450`), `shutdown_executor` Session-wide merge (`2500`), `abandon_custody` records before clearing (`2531`); `ai/src/exec/mod.rs`: `UNCONFIRMED_CUSTODY_ID`/`unconfirmed_custody_report` (`787`), `CustodyWatch::abandon_unconfirmed` (`1832`), unconfirmed report in watch; `ai/src/session.rs` `transfer_execution_to_custody` (`2020`) clears stale live executor | Converted P2 `panic_before_registration_has_recorded_session_abandonment_and_shutdown` (before-abandon fail-closed, Session shutdown Outstanding, dispatch ID, not-confirmed wording, repeated abandonment no-op, subsequent dispatch); `reset_panic_before_registration_is_abandonable` (reset path); `session_abandon_after_registration_panic_records_registry_abandonment` (panic after registration, registry path/different dispatch ID, repeated abandonment, subsequent dispatch); existing `session_panic_after_unresolved_result_keeps_barrier`/`registered_supervisor_panic_preserves_custody_and_barrier` preserved |
| N3 byte-wise `/proc/<pid>/stat` | `ai/src/exec/unix.rs`: `group_live_members_in` (`3404`) reads bytes, finds last `)`, parses state/ppid/pgrp without UTF-8 `comm`, validates required fields, skips only ENOENT/ESRCH disappearance | Converted P3 probe passes (`probe_p3_non_utf8_comm_does_not_poison_settlement`); deterministic fake-proc-root test `group_enumeration_parses_stat_bytes_with_arbitrary_comm_bytes` (non-UTF-8 comm, inner `)`, zombie, invalid parent field); existing fail-closed test retained |
| N4 separate terminal capture state | `ai/src/exec/unix.rs`: `OutputReader.capture_failed` (`~3000`), `drain_bounded` records read failure independently of takeable `error`, `final_drain` (`3034`) reports `ReadError`/`eof_reached: false`/`unobserved_remaining_possible: true`/incomplete | New `read_error_before_final_drain_is_not_reported_as_eof` (bounded drain EISDIR, take error twice, final drain ReadError incomplete); existing direct `final_drain_reports_complete_on_clean_eof`/`deadline`/`cap`/`read_error` preserved |

## P1–P7 probe disposition

| Probe | Disposition |
|---|---|
| P1 | **PASS** in original Hana probe and converted `se2a3_unix::watch_ack_then_evict_does_not_resurrect_session_barrier` at capacity 1 |
| P2 | **PASS** in original Hana probe and converted `panic_before_registration_has_recorded_session_abandonment_and_shutdown` |
| P3 | **PASS** in original Hana probe; deterministic fake-proc-root regression added per scope alternative |
| P4 | **PASS** in original Hana probe and converted `transient_enumeration_failure_settles_reclaimed_with_historical_error` |
| P5 | **PASS** in original Hana probe and converted `shutdown_huge_deadline_does_not_overflow_or_panic` |
| P6 | **PASS** in original Hana probe and converted `abandoned_report_retained_until_holder_acknowledges` at capacity 1 |
| P7 | **PASS** in original Hana probe and converted `panic_after_reclaimed_recovery_evidence_retained_until_ack` at capacity 1 |

Original probe harness (`se2a3_c1_eval_probes.rs` copied temporarily, not committed):
`7 passed; 0 failed` in 10.04 s after 4.83 s compile.

## Associated corrections

- **P4:** `cleanup_owned_with_budget` now returns `Complete` when confirmed settlement reached and the leader was reaped, even if transient errors occurred earlier; `OwnedProcess.historical_error` carries the earlier error into `CustodyReport.last_error` while the report remains `Reclaimed` and `resources_not_reclaimed: false`. Test: `transient_enumeration_failure_settles_reclaimed_with_historical_error`; original P4 passes.
- **P5:** `CustodyRegistry::shutdown` uses `Instant::checked_add` and treats unrepresentable deadlines as no finite deadline instead of panicking after closing admission. Test: `shutdown_huge_deadline_does_not_overflow_or_panic`; original P5 passes.
- **Windows BASH matching:** `is_bash_exported_function_name` compares prefix/suffix on bytes, no `text[..10]` char-boundary slice. Unit tests include a multi-byte character straddling the prefix boundary.
- **Stale executor references:** `transfer_execution_to_custody` clears `Session.live_executor`; `CustodyWatch` clears held state/executor when settled/abandoned; `Session.refresh_custody_hold` drops settled watches; `shutdown_executor` targets the re-attached executor after settlement. Test: `transferred_custody_settlement_clears_stale_executor_references`.
- **Logger attach refresh:** `Session::attach_logger` calls `refresh_custody_hold` before refusal. Test: `attach_logger_refreshes_settled_custody_before_refusal`.
- **Stale docs:** `settle_reservation` doc now states transfer failure quarantines the fresh lease inertly (no registered Drop fallback); trait `acknowledge_custody` documents holder-ack contract/backpressure; obligations record updated with C2 limitation and host ownership policy.
- **Assertions:** removed foreign-reap `!leader_exit_known || leader_exit_known` tautology, replaced with ownership-loss/resource/detail assertions; strengthened PID-free check using actual leader PID and delimiter checks; strengthened throttle test with a test-observable publish counter (`PROGRESS_SNAPSHOTS_PUBLISHED`) so coalescing cannot hide unthrottled emission; mock Running report attempts fixed to 0.
- **Attempt-count semantics:** documented `CleanupFailure.attempts` (attempts represented by that failure: 1 from one unified cleanup invocation, 0 synthetic) and `CustodyReport.attempts` (cumulative inline + reclaimer + held-lease abandonment attempts; direct terminal transitions do not increment); `CleanupFailure::unattempted` used by Session worker/executor panic syntheses; tests assert exact inline `1`, transfer failure `1`, abandonment unchanged, and synthetic `0`.

## Local verification (WSL native ext4 checkout, cached target)

Focused matrix (sequential, proxies unset):

| Target | Result | Compile (Cargo) | Test execution |
|---|---|---|---|
| `--lib` | 412 passed / 0 failed | 14.26 s | 5.26 s |
| `se1_shell` (`--test-threads=8`) | 44 passed / 0 failed | 8.40 s | 0.43 s |
| `se2a1_unix` (`--test-threads=8`) | 17 passed / 0 failed | 6.30 s | 3.86 s |
| `se2a1_unix_probes` (`--test-threads=8`) | 5 passed / 0 failed | 1.43 s | 0.25 s |
| `se2a1_unix_reclamation` (`--test-threads=8`) | 5 passed / 0 failed | 5.35 s | 2.12 s |
| `se2a2_unix` (`--test-threads=8`) | 18 passed / 0 failed | 5.21 s | 0.53 s |
| `se2a3_unix` (`--test-threads=1`) | 50 passed / 0 failed | 6.64 s | 80.75 s |
| **Total** | **551 passed / 0 failed** | **47.59 s** | **93.20 s** |

Broader regression: `cargo test --manifest-path ai/Cargo.toml --all-targets`
(once): compile 14.03 s, execution 96.92 s summed across targets, **591 passed
/ 0 failed / 1 ignored**, all green. `git diff --check` clean.

CI run IDs at exact implementation revision
`dd5aab55980e8ccf40fdef7758b8cac3635785f2`: `scope=unix-dev`
**50514888051**, `scope=full` **50514891878** (dispatched by branch ref while
its tip was exactly `dd5aab5`; queued/in-progress at submission, outcomes
UNVERIFIED — polling stopped).

## Updated deferred limitations and host gates

- No SE2b work, no production host enablement, no background jobs, no dynamic
  deadline extension, no new dependencies, no automatic abandonment.
- Host-wide descriptor isolation (obligation 2) remains a per-host SE3/SE4 gate;
  executor-internal isolation is retained and no host-wide claim is made.
- Foreign-reaper exclusion remains a host prerequisite; pre-signal revalidation
  narrows the PID-reuse window but does not eliminate it; pidfd pinning remains
  deferred debt. macOS fallback counting remains overcount-biased (safe
  direction). Linux GNU and macOS only; musl unclaimed.
- **Permanent retention limitation:** an irrecoverable custody failure
  (`Failed`/`OwnershipLost`/quarantined) that keeps its barrier held and loses
  all external executor/registry handles intentionally retains the registry
  core and reclaimer thread forever (25 ms wakeups) rather than silently
  discarding custody; no surviving handle can then abandon it. This is a known
  limitation, not permission to silently drop custody.
- **Required host ownership policy before enablement:** a host must retain an
  executor/registry handle (or Session access to it) while any unresolved
  custody entry exists; at exit it must call `shutdown(deadline)`, inspect
  `Outstanding` reports, and apply explicit recorded abandonment/ownership
  policy before dropping the final handle. It must not interpret executor-local
  `Drained` as clearing an unconfirmed Session barrier, and direct-executor
  hosts must acknowledge consumed terminal reports to avoid bounded-retention
  pre-fork admission refusal.
- Production recording of stream and structured cleanup-failure fields remains
  an SE3 requirement; host-wide CLOEXEC audit, hidden-permission/proc
  availability check, real approval/recording flow, bounded redaction spill,
  preserve `gev -c`/daemon shell refusal, and Windows SE2b acceptance remain
  enablement gates.

## Plan / log

- 2026-12-20 00:43 +0800: Session started; task record created in `gev` repo and
  untracked task files staged before implementation. Verified branch refs:
  `171477c` C1 implementation, `bb677df` task-only tip, `20e87b4` baseline;
  removed clean temporary `gev-eval` worktree and checked out
  `se2a3-unix-integration-custody` in persistent `/home/blacketherjojo/src/gev`.
- Implemented N1–N4 + associated corrections; targeted probes converted; local
  lib/se2a3 runs and original Hana probes green.
- Consolidated focused matrix and `--all-targets` green; obligations record
  updated; implementation committed and pushed unmerged at `dd5aab5`; CI
  dispatched at that exact SHA (IDs above, polling stopped); task record
  archived in task-only tail.
