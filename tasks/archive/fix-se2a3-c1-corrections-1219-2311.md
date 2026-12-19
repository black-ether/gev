# SE2a.3-C1 — Consolidated Corrective Implementation

- Agent: Ether
- Started: 2026-12-19 23:11 +0800
- Completed: 2026-12-19 23:52 +0800
- Branch: `se2a3-unix-integration-custody`
- Baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`
- Rejected candidate: `84d8dcff02b706b070f8b2a517dcc806d505f87b`
- Final implementation revision: `171477c972fd49ef1afe210190c6ceac438a084a`
  (implementation commits: `bf36352`, `e50dcb9`, `35afe51`, `171477c`)
- Evaluation: `SE2A3-E1-EVALUATION-Pi.md` (B1–B13 + obligation closure table)

## Report (final, at top)

- Outcome: **done (implementation completion)** — all B1–B13 corrections and
  the evaluation's in-scope obligation-closure deficiencies are implemented,
  locally verified and pushed on `se2a3-unix-integration-custody`, left
  **UNMERGED** for independent re-evaluation. No production host enablement.
- What changed:
  - **Checkpoint A (`bf36352`)**: per-dispatch identity (`DispatchId`) in
    `PreparedExecRequest`/`CustodyReport`; registry core kept alive by the
    reclaimer independent of the executor facade; post-fork `CustodyDeposit`
    guard + registry quarantine (no hidden Drop cleanup / untracked thread);
    transfer publishes `Cleaning` before waking the reclaimer; observation-safe
    terminal retention via explicit acknowledgment; Session recovers custody by
    dispatch identity on worker/supervisor panic and never releases a
    non-`Complete` result barrier without custody evidence.
  - **Checkpoint B (`bf36352`)**: `shutdown` reports `Failed`/`OwnershipLost` as
    `Outstanding`, never `Drained`; atomic admission closure under the registry
    map lock; recorded `Abandoned` transitions for ownership-lost,
    failed/quarantined, pending and still-supervised entries; Session APIs cover
    transferred `CustodyWatch` custody; mock/real custody/abandon semantics
    reconciled.
  - **Checkpoint C (`bf36352`)**: ownership revalidation immediately before every
    signal, including KILL escalation after a cached exit; Linux `/proc`
    enumeration fails closed except ENOENT/ESRCH disappearance.
  - **Checkpoint D (`bf36352`)**: Session hands `MailboxSink` to every executor
    including the mock; Unix progress mailbox keyed by `DispatchId`; snapshot
    throttle (≥4 KiB new and ≥100 ms between snapshots); structured
    `CleanupFailure` (phase, leader_exit_known, live_members, attempts,
    PID-free reason); attempt accounting; host `ExecResultSummary.stream` fields
    and lower-bound truncation wording; executor/scope/sink attach refusals
    while active or custody-held.
  - Regression commits by checkpoint: `e50dcb9` (A/B probe conversions and
    lifecycle blockers), `35afe51` (C grace-window revalidation; B11 unit test in
    `unix.rs`), `171477c` (D progress/mailbox/throttle/reporting/attach).
- How: architectural lifecycle correction around one per-dispatch record,
  explicit lease ownership/state transitions, deposit/quarantine preservation,
  observation-safe retention and a uniform mailbox boundary; details in
  "Ownership and state transitions" below.
- Verification: local focused matrix at `171477c` all green — `--lib` 410,
  `se1_shell` 44, `se2a1_unix` 17, `se2a1_unix_probes` 5,
  `se2a1_unix_reclamation` 5, `se2a2_unix` 18, `se2a3_unix` 40; broader
  `cargo test --manifest-path ai/Cargo.toml --all-targets` green (410 lib +
  all integration targets). `git diff --check` clean. Timings in "Local
  verification" below.
- CI: dispatched at exact implementation revision `171477c972fd49ef1afe210190c6ceac438a084a`
  before any task tail: `scope=unix-dev` run **50507217729** (in-progress when
  recorded) and `scope=full` run **50507231355** (queued when recorded);
  polling stopped after recording IDs (outcomes UNVERIFIED here).
  Direct dispatch by SHA returned HTTP 422, so both were dispatched by branch
  name while its tip was exactly `171477c`.
- Left over: independent re-evaluation; CI outcomes; deferred debt/host gates
  below. No SE2b work, no production host enablement, no background jobs, no new
  dependencies.

## Original prompt (verbatim)

# SE2a.3-C1 — Consolidated Corrective Implementation

Implement the corrections identified in your SE2A3-E1 independent evaluation.

You are now acting as the implementer, not the acceptance evaluator.

## References

Repository: `C:\Users\ncode\scripts\gev`

Branch: `se2a3-unix-integration-custody`

Rejected candidate: `84d8dcff02b706b070f8b2a517dcc806d505f87b`

Accepted baseline: `20e87b4312b4bb1090d3f56f9c0d1b28710a4bc9`

Authoritative documents:

- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md`
- `C:\Users\ncode\Downloads\SE2A3-E1-EVALUATION-Pi\SE2A3-E1-EVALUATION-Pi.md`
- `C:\Users\ncode\Downloads\SE2A3-E1-EVALUATION-Pi\SE2A3-E1-PROBES\`
- `tasks/archive/feat-se2a3-unix-integration-1219-1824.md`
- `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`
- `tasks/archive/docs-se2a2-consolidation-1219-1402.md`

Verify reference locations and revision identity before editing. Reuse your native Linux worktree and existing Cargo cache.
## Env:
git version 2.39.0.windows.1 in Terminal app

## 1. Resolve the architectural causes

Address all B1–B13 findings and the additional in-scope deficiencies in your evaluation's obligation closure table.

Do not treat them as independent patches where they share an underlying lifecycle defect.

Before editing, establish a concise internal correction design covering:

- Per-dispatch identity established before worker execution.
- Custody visibility independent of successful `ExecResult` delivery.
- Registry lifetime independent of executor facade lifetime.
- Explicit ownership and state transitions across fork, transfer, panic, reclamation, abandonment and shutdown.
- Atomic admission closure.
- Observation-safe completion evidence retention.
- Progress isolation across Sessions.
- Bounded resources without silent ownership loss.

A per-dispatch record or equivalent mechanism is preferred over attempting to recover custody identity from a missing terminal result.

Preserve the approved executor-owned custody architecture and replaceable platform-independent boundary.

## 2. Implementation checkpoints

### A. Custody and dispatch lifetime

Resolve B1, B5, B8, B9 and B10.

Ensure that neither panic, facade destruction, report eviction nor failed transfer can erase outstanding custody or falsely release the Session barrier.

### B. Registry state and shutdown

Resolve B2, B3 and B6.

Distinguish terminal failure from successful reclamation.

Make abandonment explicit, observable and consistent across normal and exceptional states. Do not silently abandon resources or enable abandonment in production hosts.

### C. Unix ownership safety

Resolve B4 and B11.

Revalidate ownership before signalling, including escalation after a cached leader exit.

Handle enumeration failures conservatively. Preserve the existing host-wide foreign-reaper exclusion requirement; do not claim that revalidation alone eliminates every possible PID reuse race.

### D. Progress, Session guards and reporting

Resolve B7, B12 and B13.

Complete the approved mailbox boundary for all executors, including the mock.

Address snapshot throttling, structured resource reporting, attempt accounting, host-facing stream completeness and lower-bound wording identified in the evaluation.

## 3. Constraints

- No SE2b work.
- No production host enablement.
- No background job implementation.
- No dynamic deadline extension.
- No new dependencies without explicit approval.
- No weakening of accepted SE1, SE2a.1 or SE2a.2 guarantees.
- No second registered cleanup algorithm.
- No untracked reclamation threads.
- No automatic abandonment.
- Preserve existing user files.

If a correction requires materially changing the approved architecture, stop and present the contradiction before proceeding.

## 4. Verification

Reuse the independent adversarial probes as regression tests.

The original defect-reproduction assertions must be converted into assertions of correct behaviour. A passing probe must demonstrate the corrected invariant, not successful reproduction of the old defect.

Add deterministic tests for code-proven blockers that lacked executable probes.

Test exceptional paths, not only normal completion.

Run focused tests after each implementation checkpoint. Run the broader affected suites once after consolidation.

Do not repeatedly dispatch full CI for intermediate commits.

Dispatch unix-dev and full CI only after local verification passes at the final implementation revision. Stop polling after recording the run IDs.

## 5. Deliverables

Provide:

- Implementation commits organised by correction checkpoint.
- B1–B13 closure table with code references and regression evidence.
- Updated obligation closure table.
- Explicit ownership/state-transition description.
- Remaining limitations and deferred host gates.
- Local verification results and separate compilation/test timings.
- Exact final implementation SHA and CI run IDs.
- Flowork task record.

Push the corrected candidate, but leave it unmerged.

Report implementation completion, not independent acceptance. Final acceptance belongs to a separate evaluator.

## Requirements checklist

- [x] Checkpoint A: B1, B5, B8, B9, B10 — per-dispatch identity, registry/facade lifetime, panic custody, observation-safe retention, transfer ordering/no hidden Drop.
- [x] Checkpoint B: B2, B3, B6 — terminal failure vs reclamation, explicit abandonment all states, atomic admission/shutdown.
- [x] Checkpoint C: B4, B11 — ownership revalidation before signalling/escalation; fail-closed enumeration.
- [x] Checkpoint D: B7, B12, B13 — dispatch-keyed progress, MailboxSink for mock/all, snapshot throttle, structured failure/attempts, host stream summary/lower-bound wording, attach refusals.
- [x] Reuse probes as corrected-invariant regressions; add deterministic tests for code-proven blockers and exceptional paths.
- [x] Focused tests per checkpoint; broader affected suites once; local timings split compile/test.
- [x] Update obligation closure table + archived task record; produce B1–B13 closure table, state transitions, limits/gates.
- [x] Commit by checkpoint, push corrected candidate unmerged, dispatch unix-dev + full CI at exact final SHA and record run IDs without polling.

## B1–B13 closure table

| # | Correction | Code references (at `171477c`) | Regression evidence |
|---|---|---|---|
| B1 | Registry outlives dropped facade; no silent loss on channel disconnect | `ai/src/exec/unix.rs`: `RegistryInner`/`CustodyRegistry` (`~1100–1210`), `reclaimer_main` holds `Arc<RegistryInner>` and exit condition (`~1802–1990`); `ensure_reclaimer` retained handle (`~1210`) | `ai/tests/se2a3_unix.rs::dropped_facade_without_keeper_keeps_custody_and_reclaims`, `reclaimer_thread_exits_after_facade_drop_and_drain`; existing `registry_outlives_facade_drop_while_entries_remain` |
| B2 | `shutdown` never reports `Drained` while unresolved/failed/ownership-lost custody holds the barrier | `ai/src/exec/unix.rs::CustodyRegistry::shutdown` (`~1377`), `outstanding` filters `!releases_barrier()` | `se2a3_unix.rs::foreign_reap_is_ownership_loss_and_stops_signalling` (shutdown Outstanding → abandon → Drained), `shutdown_reports_outstanding_within_deadline_and_closes_admission` |
| B3 | Explicit recorded abandonment for ownership-lost, failed/quarantined, pending and still-supervised; Session exposes transferred custody | `unix.rs::CustodyRegistry::abandon` (`~1422`), `try_direct_abandon` (`~1470`), `reclaim_abandon` (`~2083`); `mod.rs::CustodyWatch::{custody_report,abandon_custody}`; `session.rs::custody_status/outstanding_custody/abandon_custody`; `mock.rs::abandon_custody` reconciled | `abandon_records_not_reclaimed_and_is_terminal`, `abandon_still_supervised_entry_cancels_and_records_abandoned`, `reclaimer_panic_quarantines_lease_and_abandon_records_not_reclaimed`, `transferred_custody_is_observable_and_abandonable_through_session`, `session_abandon_releases_barrier_with_recorded_transition` |
| B4 | Revalidate ownership before every signal, including KILL after cached exit; no signal after ownership loss | `unix.rs::revalidate_ownership` (`~3195`), `signal_with_confirmation` (`~3288`), `cleanup_owned_with_budget` grace/KILL loops (`~3518+`), `ReapOutcome` (`~3215`) | `grace_window_foreign_reap_stops_before_kill` (converted Probe 9; member survives, exit-known true); `foreign_reap_is_ownership_loss_and_stops_signalling` |
| B5 | Per-dispatch identity, panic custody recovery, no synthesized token-less release / `SurvivorsPossible` misuse | `mod.rs::DispatchId` (`~68`), `PreparedExecRequest.dispatch_id`, `CustodyReport.dispatch_id` (`~729`), `ShellExecutor::custody_status_for_dispatch` (`~830`), `recover_dispatch_custody` (`~mod.rs` 1450s), `parked_result`/joiner recovery; `unix.rs::CustodyReservation::deposit_handle`/`CustodyDeposit` (`~1753`)/`finish_unwound` (`~1521`); `session.rs::poll_execution_result` (`~2561`) | `session_panic_after_unresolved_result_keeps_barrier` (converted Probe 6), `registered_supervisor_panic_preserves_custody_and_barrier`; panic paths now `CleanupFailure` not `SurvivorsPossible` |
| B6 | Atomic admission closure with shutdown | `unix.rs::reserve` checks `closed` and inserts under `map_lock`; `shutdown` sets `closed` under same lock (`~1255`, `~1377`) | `reserve_and_shutdown_admission_are_atomic` (200 stress iterations, 0 violations), `shutdown_reports_outstanding_within_deadline_and_closes_admission` |
| B7 | Progress mailbox keyed by globally unique dispatch identity, not Session-local `ExecutionId` | `mod.rs::DispatchId`; `unix_shell.rs` mailboxes `HashMap<DispatchId, ...>` (`~518–735`); `session.rs::ExecProgress` (`~631`) | `dispatch_keyed_progress_mailboxes_isolate_same_execution_id` (converted Probe 3; same `ExecutionId(903)`, independent mailboxes survive completion) |
| B8 | Observation-safe terminal report retention; barrier failures never evicted; explicit acknowledgment | `unix.rs::RegistryMap::remove`, `reserve` eviction predicate `releases_barrier() && observed` (`~1255`), `acknowledge` (`~1513`), `mark_reclaimed(observed)`; `mod.rs::ShellExecutor::acknowledge_custody` (`~881`); Session/`CustodyWatch` acknowledge on release | `terminal_report_retained_until_acknowledged_and_evicts_only_after` (converted Probe 4); `reclaimer_panic_quarantines_lease_and_abandon_records_not_reclaimed` |
| B9 | No registered transfer-failure hidden Drop/untracked thread; post-fork reservation preserves entry | `unix.rs::settle_reservation` (`~713`), `CustodyReservation::transfer`/`quarantine_failed` (`~1648`, `~1702`), `CustodyReservation::Drop` post-fork (`~1720`), `CustodyDeposit::on_owned_drop`, `finish_unwound`, `FAIL_LEASE_TRANSFER` seam (`~207`) | `lease_transfer_failure_quarantines_without_hidden_drop_cleanup`, unit `exec::unix::tests::post_fork_reservation_drop_preserves_entry_and_is_abandonable` |
| B10 | Transfer publishes `Cleaning` before waking reclaimer; terminal state cannot be overwritten | `unix.rs::CustodyReservation::transfer` (`~1648`) publishes state before `tx.send` | `repeated_unresolved_transfers_do_not_leave_cleaning_phase_stuck` (5 transfer/reclaim cycles; attempts ≥2, Reclaimed with exit-known) |
| B11 | Linux `/proc` enumeration fails closed; only ENOENT/ESRCH disappearance skippable | `unix.rs::group_live_members_in` (`~3338`) | unit `exec::unix::tests::group_enumeration_fails_closed_on_unreadable_or_malformed_entries` (missing stat skipped, malformed/non-ENOENT error fails, valid count/exclusion) |
| B12 | All executors including mock use mailbox boundary; no host sink code on worker/supervisor thread | `session.rs::MailboxSink` (`~619`), `approve` passes `MailboxSink` to executor and `RedactingSink` only on `poll`; `mock.rs::execute` calls sink (mailbox store only) | `mock_progress_is_forwarded_on_poll_thread_not_worker_thread` (converted Probe 7; sink thread == poll thread); `mailbox_progress_is_pulled_not_pushed_and_sink_untouched_during_execute` |
| B13 | Executor/scope/sink attachment refuses while execution active or custody unresolved | `session.rs::execution_attachment_refusal` (`~1144`), `attach_executor` (`~1166`), `attach_exec_scope` (`~1184`), `attach_execution_sink` (`~1197`) returning `Result<(), LoggerAttachRefusal>` | `attach_operations_refuse_while_active_or_custody_held`; updated SE1 `se1_executor_attachment_changes_do_not_alter_approved_execution` asserts live refusal |

Additional in-scope closure deficiencies:
- Snapshot throttling invariant 9: `unix_shell.rs::SNAPSHOT_MIN_INTERVAL=100ms`,
  `SNAPSHOT_MIN_NEW_BYTES=4096`, throttled callback (`~518–660`); test
  `snapshot_emission_is_throttled`.
- Structured resource reporting / attempt accounting / PID-free errors:
  `mod.rs::CleanupFailure` (`~501`), `unix.rs::cleanup_failure` (`~3488`),
  `CustodyReservation::begin_cleanup_attempt` (`~1600`), reclaimer
  `reclaim_attempt` (`~2008`), accurate `leader_exit_known` tracking on
  `OwnedProcess`; `ExecResultSummary.cleanup_failure` (`session.rs:305`);
  tests `failed_cleanup_is_structured_attempt_counted_and_pid_free`,
  `reclaimer_panic_quarantines_lease_and_abandon_records_not_reclaimed`.
- Host-facing stream completeness + lower-bound wording:
  `session.rs::ExecResultSummary.stream` (`~309`),
  `format_execution_observation` lower-bound wording; test
  `host_summary_carries_stream_completeness_and_lower_bound_wording`.
- BASH exported-function matching now uses platform comparison on Windows
  (`mod.rs::is_bash_exported_function_name`).

## Updated obligation closure table (SE2a.3-C1 at `171477c`)

| # | Obligation | Status at C1 | Evidence / remaining gate |
|---|---|---|---|
| 1 | Signal inheritance / timeout-domain / bounded consumer | RESOLVED for integration | Child signal sanitisation retained (SE2a.2); mock now uses MailboxSink; Unix callback only collector + throttled mailbox (≥4 KiB/100 ms); blocked-consumer cancel/timeout measured in E1 (7.14 ms / 401.49 ms) and existing test passes. Hosts still own their own sink behavior. |
| 2 | Host-wide descriptor isolation | REMAINS PER-HOST GATE | Executor-internal CLOEXEC/SPAWN_SERIAL unchanged; no host enabled; no host-wide claim. SE3/SE4 CLOEXEC audit required. |
| 3 | SIGCHLD / foreign-reaper exclusion | RESOLVED at executor level; per-host exclusion remains gate | Pre-spawn ignored/SA_NOCLDWAIT refusal retained; B4 fixed with pre-signal revalidation incl. KILL escalation; grace-window regression proves member survives. Revalidation does not eliminate PID reuse race; host must not reap executor children. |
| 4 | Unresolved-process custody contract | RESOLVED | Per-dispatch `CustodyId`/`DispatchId`, `CustodyReport`, trait surface, panic recovery, explicit abandonment, mock/real parity; B1/B3/B5 closed with tests. |
| 5 | Custody registry / completion / barrier / host-exit | RESOLVED in library | One reclaimer tracked/owned via core `Arc`; explicit state machine; shutdown never Drained on Failed/OwnershipLost; atomic closure; abandonment recorded across states. Abrupt host exit cannot guarantee descendant cleanup: hosts must call `shutdown` before exit (SE3/SE4 gate). |
| 6 | Failed-cleanup resource identification | RESOLVED | Structured PID-free `CleanupFailure` (phase, exit-known, live_members, attempts, resources_not_reclaimed) plus `CustodyReport`; inline/reclaimer/abandon attempts counted accurately; test asserts. |
| 7 | Final-drain truncation accounting | RESOLVED | `DrainReport`/`StreamCaptureReport`; `Complete` only on clean EOF; host `ExecResultSummary.stream` and history/observation incomplete + lower-bound wording; test asserts host summary and wording. |
| 8 | Hidden second Drop cleanup attempt | RESOLVED for registered path | Transfer failure/panic/abandon path quarantines with inert Drop; no untracked thread; source owner inert; post-fork reservation never removes entry; unregistered `execute_prepared` path retains SE2a.1 backstop by design. |
| 9 | `Finished` wording | DONE (previous; retained) | `CustodyOutcome::Settled`; no `Finished`. |
| 10 | Final-drain panic staging | DONE (previous; retained) | Deterministic `PANIC_IN_FINAL_DRAIN` test retained; new registered supervisor panic seam/test added. |
| 11 | Enumeration / process-identity reliability | PARTIAL: Linux fail-closed fixed; remainder deferred | Linux per-entry fail-closed with only ENOENT/ESRCH skip added and unit-tested. macOS fallback overcount (safe direction), `/proc` hidepid unreadability now fail-closed, pidfd identity pinning still deferred host gate/debt. |

## Ownership and state transitions

- **Dispatch identity:** Session mints a process-global `DispatchId` when
  preparing a request; it namespaces the Session-local `ExecutionId` across
  Sessions sharing an executor. The registry stores it in the entry and
  `CustodyReport`; the Unix progress mailbox and panic recovery use it.
- **Reservation:** `CustodyRegistry::reserve` runs pre-fork, ensures the single
  reclaimer exists and atomically checks `closed` + inserts the entry under the
  map lock. The reservation starts PreFork; pre-fork refusal/cancel removes the
  entry. Capacity admits only entries that do not release the barrier.
- **Fork/post-fork:** successful fork marks the reservation PostFork and attaches
  a `CustodyDeposit` to the supervisor's `OwnedProcess`. The supervisor is the
  sole active lease holder (`Running` → `Cleaning`), and increments the attempt
  count. Post-fork reservation Drop never removes an entry; an unwind without
  explicit settlement deposits the lease into registry quarantine and records
  `Failed` (or `Reclaimed`/`OwnershipLost` if already established).
- **Settlement:** reaped → `Reclaimed` (inline result carries no token; report
  marked observed); ownership lost → `OwnershipLost` (token published, no
  further identity signalling, exit-known is actual); unresolved → lease
  transferred to the reclaimer as a fresh inert Drop-owned lease after
  publishing `Cleaning`, source owner made inert. Transfer failure quarantines
  the lease under registry ownership and records `Failed` (token published).
- **Reclaimer:** one thread owns the registry core `Arc` while pending,
  quarantined or barrier-held entries exist. It runs only
  `cleanup_owned_with_budget` in bounded 750 ms round-robin attempts:
  `Reclaimed` on reaped, `OwnershipLost` on lost ownership, `Unresolved` between
  retries. A panicked attempt quarantines the lease and records `Failed`; the
  lease is never dropped through a cleanup destructor. The thread exits only
  when no external handle remains and no pending/quarantine/barrier-held entry
  exists.
- **Abandonment:** explicit only. Pending/unresolved entries get one final
  ownership-checked budgeted attempt: `Reclaimed` if reaped, otherwise recorded
  `Abandoned` with `resources_not_reclaimed=true` and latest failure (lease made
  inert). `OwnershipLost` transitions directly to `Abandoned` without any
  attempt against the lost identity. Quarantined `Failed` entries remove the
  inert lease and record `Abandoned` without another attempt. Running/Cleaning
  entries are cancelled and wait for settlement/transfer to record the terminal
  transition. No automatic abandonment exists.
- **Shutdown:** closes admission under the map lock, cancels non-released
  controls, waits up to the deadline for non-terminal entries, and returns
  `Drained` only when every entry releases the barrier (`Reclaimed` or recorded
  `Abandoned`); `Failed`/`OwnershipLost` are `Outstanding`. It never exceeds its
  deadline and does not join the reclaimer beyond it.
- **Retention:** entries releasing the barrier are evictable only under
  capacity pressure and only after explicit acknowledgment (`Reclaimed` inline
  counts as observed; token holders acknowledge on observing release). Barrier
  holding entries are never evicted; total retained report slots are bounded by
  refusing pre-fork admission if unacknowledged reports fill `2 × capacity`.
- **Session barrier:** held while worker is live, pending ownership transfer,
  unresolved registry token, unconfirmed non-`Complete` evidence, or transferred
  `CustodyWatch` outstanding; released only after worker join/delivery and a
  barrier-releasing registry phase. Panic recovery by `DispatchId`/outstanding
  preserves token; missing entry is fail-closed, never treated as reclaimed.
- **Progress:** Session gives every executor a bounded single-slot `MailboxSink`
  (mock stores snapshots there); Unix supervisor publishes throttled snapshots
  to its `DispatchId`-keyed mailbox. `Session::poll` pulls and forwards through
  `RedactingSink` only on the host poll thread. Host sink code never runs on
  worker/supervisor threads.

## Local verification (at `171477c`, WSL Debian Linux, cached target)

Focused matrix (sequential; proxies unset):

| Target | Result | Compile (Cargo) | Test execution | Wall |
|---|---|---|---:|---:|---:|
| `--lib` | 410 passed / 0 failed | 3.14 s | 10.18 s | 13.77 s |
| `se1_shell` (`--test-threads=8`) | 44 passed / 0 failed | 27.86 s | 0.58 s | 28.53 s |
| `se2a1_unix` (`--test-threads=8`) | 17 passed / 0 failed | 0.33 s | 4.61 s | 5.02 s |
| `se2a1_unix_probes` (`--test-threads=8`) | 5 passed / 0 failed | 1.68 s | 0.25 s | 2.01 s |
| `se2a1_unix_reclamation` (`--test-threads=8`) | 5 passed / 0 failed | 0.29 s | 2.54 s | 2.90 s |
| `se2a2_unix` (`--test-threads=8`) | 18 passed / 0 failed | 5.40 s | 0.93 s | 6.39 s |
| `se2a3_unix` (`--test-threads=1`) | 40 passed / 0 failed | 7.53 s | 68.15 s | 75.75 s |
| **Total** | **539 passed / 0 failed** | **46.23 s** | **87.24 s** | **134.36 s** |

Broader regression: `cargo test --manifest-path ai/Cargo.toml --all-targets`
(once): compile 17.09 s, test execution 84.38 s, wall 101.59 s, all targets
green (410 lib + 12 `ai_client`, 5 `ai_host_proof`, 2 `ai_real_provider`,
16 `ai_session`, 3 `ai_stored`, 1 `c1_downgrade_gate`, 1
`se1_collector_memory`, 0+1 ignored `se1_collector_perf`, and all SE shell
targets above). `git diff --check` clean.

CI run IDs at exact implementation revision
`171477c972fd49ef1afe210190c6ceac438a084a`: unix-dev **50507217729**,
full **50507231355** (dispatched by branch ref while tip was `171477c`; queued/
in-progress at submission, outcomes UNVERIFIED — polling stopped).

## Remaining limitations and deferred host gates

- No SE2b work, no production host enablement, no background jobs, no dynamic
  deadline extension, no new dependencies, no second cleanup algorithm, no
  untracked reclamation threads, no automatic abandonment.
- **Obligation 2 (host-wide descriptor isolation)** remains a per-host SE3/SE4
  gate; executor-internal isolation is retained and no host-wide claim is made.
- **Foreign-reaper exclusion** remains a host prerequisite: pre-signal
  revalidation narrows the PID-reuse window but cannot eliminate it; a pidfd
  identity pin is not adopted (debt 11). macOS fallback counting remains
  overcount-biased (safe direction).
- **musl / other Unix** unverified and unclaimed; Linux GNU and macOS only.
- **Abrupt host exit** cannot guarantee descendant cleanup; hosts must call
  `shutdown(deadline)` before exit and handle `Outstanding` with structured
  reports. A dropped final facade with unresolved/barrier-held entries keeps the
  registry core owned by its reclaimer rather than silently losing custody;
  shutdown/abandon through a surviving handle is the intended exit path.
- **Host enablement gates** (SE3/SE4): SE2a.3 independent re-evaluation;
  host-wide CLOEXEC audit; no foreign SIGCHLD consumers/reapers; real approval
  and production execution logging; bounded compliant redaction spill/documented
  omission; preserve `gev -c`/daemon shell refusal; Windows requires SE2b.
