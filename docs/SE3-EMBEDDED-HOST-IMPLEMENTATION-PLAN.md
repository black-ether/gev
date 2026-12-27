# SE3 embedded CLI integration design and implementation plan

**Proposed design · 2026-12-22**

Base `feat/se2-host-safety` at `76a5d916f134d12f35149986f4d84b3421c37b2a`. SE2-H has independent
acceptance. Final cross-platform CI and packaging are in progress at handoff. Hosts remain disabled.
This document proposes no change to that status.

Give one embedded ask a process-owned executor and one serial execution path under Session
ownership. Let Session continue to own the turn, capability authorization and worker. Enforce the
single native execution limit inside the existing registry reservation. Keep the Session available
through explicit shutdown so that even work invisible to the registry is accounted for. Use the
existing research logger with mode-dependent defaults, bounded isolated writes and omit optional
spill in V1.

**Owner policy amendments (2026-12-22, explicit policy changes — not implementation defects).**

1. **Capability-level shell authorization replaces per-command consent.** Explicitly enabling `SHELL`
   in the effective configuration authorizes autonomous shell execution for the committed turn;
   `SHELL` remains disabled by default. Remove per-command consent, approval cards, confirmation
   prompts, approval input adapters, deny decisions, command allowlists, risk classifiers and
   approval modes. Remove interactive-terminal requirements that existed solely to obtain consent;
   preserve independently necessary host safety requirements. Preserve capability freshness and
   committed-turn capability semantics, strict grammar/validation, execution identity and dispatch
   correlation, pinned shell/cwd/environment contracts, credential exclusion/redaction, atomic
   single-execution admission, resource/timeout/cancellation/cleanup/custody, recording/refusal
   evidence, generation-only `gev -c`, and daemon/editor enablement restrictions. Accepted SE2
   native mechanisms remain intact.
2. **Mode-dependent logging defaults.** Enable session logging by default only for embedded asks
   with effective `SHELL`. NEED-only asks and generation-only routes (`gev -c`) default to off.
   Resolve the default from effective SHELL before Session initialization and the first provider
   request. API request count, actual tool usage, response length and command
   count play no role. Preserve explicit logging overrides in both directions and distinguish explicit settings
   from unspecified defaults. Reuse the existing logger and recording format, preserve credential
   redaction, private file creation, bounded asynchronous recording and graceful degradation,
   ensure logging failure never prevents an otherwise eligible execution or compromises cleanup,
   and retain the SE3 V1 decision to omit full-output spill. Do not introduce a separate agent
   logger.

## Basis and delivery order

The external files below are in the sibling `gev-docs/` tree. SHA-256 prefixes match the [H-E2
authority record](../tasks/archive/eval-se2-h-e2-host-safety-1222-2123.md). Later owner amendments
govern earlier alternatives.

| Authority | Revision used | Consequence |
|---|---|---|
| `SE0-FINAL-AMENDED-SPECIFICATION.md` | `91E0858C299E`, A1–A11, B6, application lifetime addendum, 2026-12-22 owner policy amendments (previously `2028C9376439`) | Capability-level shell authorization (no per-command consent), mode-dependent logging default, privacy, recording and explicit application shutdown |
| `SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md` | `D1686C7F5BED`, B, C1–C5, A1–A3 (previously `FC77E1D7616C`) | Process-terminal shutdown, concrete ownership, approved Windows defaults, accepted Unix limitations and owner policy clarification; native mechanisms unchanged |
| `context/SE2-H-IMPLEMENTATION-PLAN-PI.md` | `B44E2917A816`, D1–D9, §9, A1–A4 (previously `09C5E6DD3FC2`) | Atomic exclusion, launch reachability, exit **3** over every answer outcome, separate I/O latency evidence and owner policy clarification; native mechanisms unchanged |

[MAP](../MAP.md) and the [H-E1](../tasks/archive/eval-se2-h-e1-host-safety-1222-1429.md) →
[H-E2](../tasks/archive/eval-se2-h-e2-host-safety-1222-2123.md) →
[H-E3](../tasks/archive/eval-se2-h-e3-macos-1222-2215.md) records establish the baseline. H-E2
closed findings 1, 2, 4, 5 and 7 for its scope. H-E3 accepted the remaining Darwin corrections at
`8142087` and carried the SE3 handoff forward. The [SE1-F implementation
record](../tasks/archive/feat-se1-f-capabilities-1217-2203.md) stops at submission. The [subsequent
SE2a1 record](../tasks/archive/feat-se2a1-unix-supervision-1218-0115.md) explicitly records accepted
SE1-F `64d5ddd85a09c210deaf1c73a4e54e9a22357806`, verified as an ancestor of this base.

**Implementation order A → B → D → C → E.** D precedes attachment because the current worker,
cancellation and joiner can all wait on synchronous logging and D defines the mode-dependent
logging resolution reused by C. B removes the superseded per-command consent state/interfaces and
defines the shutdown report and deadline with test sinks. D implements the production sink and
logging-default resolution and is accepted locally and architecturally. Outstanding D macOS
verification moves to E. Proceed with C without waiting for or rerunning D CI. C exercises the
exact autonomous composition through a test-only entry first. Once the launch eligibility,
ownership and safety proofs pass, wire the production CLI route and verify it locally within C
using the existing explicit SHELL configuration. Proceed directly between these steps. SHELL
remains disabled by default. E owns final cross-platform verification and release acceptance.
The suggested APIs, time budgets and queue sizes below are design choices to validate, separate
from the owner-approved resource defaults.

| Slice | Deliverable | Depends on | Completion evidence |
|---|---|---|---|
| A | Single owner and atomic admission | Accepted custody and facades | Deterministic races, both native reservation paths |
| B | Direct dispatch, retirement, obsolete approval-interface removal and exit composition | A | Distinct direct-dispatch/refusal, drained, unresolved and blocked-I/O tests |
| D | Production recording, mode-dependent logging defaults and no spill | B report and finish contracts | Real records, defaults/overrides, privacy, failure and bounded-memory tests |
| C | Production embedded ask with opt-in SHELL, autonomous dispatch and interruption | A, B, accepted local D and launch checks below | Test-only composition first, then local native production-route, interruption and negative-route evidence |
| E | Candidate verification and enablement decision | All preceding slices | Exact-revision platform results and real-provider smoke |

## A · One owner and one admitted execution

### Integration

Add a private `cli/src/embedded.rs` owner, constructed once on the eligible branch of
`cli/src/ask.rs`. Declare the module in `main.rs`. Use a target alias for
`gev_ai::exec::unix_shell::UnixShellExecutor` on Linux/macOS and
`gev_ai::exec::WindowsShellExecutor` on Windows. Unsupported targets keep refusal. Store an
`Arc<PlatformExecutor>` through reporting. Coerce a **clone of that Arc** to
`Arc<dyn ShellExecutor>` for `Session::attach_executor`. The owner holds the current
`session_driver::Driver` and alone can call its embedded shutdown and retirement methods. No
free-standing executor factory per turn, public clone of the owner, downcast, registry replacement,
per-command consent surface or second execution loop.

* Windows already exposes `resources()` through `ai/src/exec/windows/transport/executor.rs` and
  anchors the actual core in `windows/registry.rs::WindowsOwnershipRegistry::new` via `OnceLock`.
  Use that same core. Never construct a separate one-slot Windows registry.
* Unix `unix_shell.rs::registry()` returns the public `unix.rs::CustodyRegistry` wrapper. Add a
  read-only `resources()` forwarding to `inner.resources()` there. Re-export `ResourceStatus` and
  `ResourceState` from `exec/mod.rs` for both targets, preserving the Windows exports. Keep the
  backend and map private. Reuse the same Unix instance for the entire process route.
* Keep `ShellExecutor` unchanged. The existing trait already supports shutdown, dispatch recovery,
  status, progress and acknowledgement. Keep the concrete view for diagnostics and the final
  consistency check.

### Two intervals must be covered

**Dispatch through worker completion.** Serialize direct dispatch, cancel, replacement and exit on
the owner's mutable driver. Never hand out an independently usable Session. From the Session's
single direct-dispatch transition (under the committed-turn capability snapshot) until result
consumption or confirmed transfer settlement, retain that driver exclusively, including before the
worker reaches `reserve`. B defines the query for this interval. An unresolved result can coexist
with a provider follow-up. Refuse a further SHELL request while held, even if the provider has
already responded. An advisory busy check may avoid a dispatch attempt; it cannot grant
authorization or replace the held execution. Authorization comes only from the committed-turn
`SHELL` capability; no user prompt or decision occurs.

**Reservation through actual disposal.** Introduce one internal, opt-in embedded binding in
`ai/src/exec/custody.rs`. Review this small shared change separately at A before wiring the CLI
(Plan §9). A bare host mutex around `execute` would release too early. A public `resources()` read
followed by `execute` races another reservation and late publication. Reducing the general capacity
would change report pressure and independent-Session semantics.

1. Add `for_embedded_host()` constructors on the two concrete facades. Bind the underlying registry
   once under its map lock before exposing the facade. Store a sticky embedded flag in `RegistryMap`
   and a private marker on the bound registry handle inherited by clones. Refuse a second binding or
   a closed core. Once bound, reject reservations from ordinary handles to that core, including
   older or recreated Windows facades. Mark only a private clone of the anchored handle so the
   Windows `OnceLock` itself never hands out a bound handle. No unbind on drop. Unbound registries
   retain current behavior. The CLI has one Unix construction site and no raw execution path.
2. In `CustodyRegistry<B>::reserve` (1183–1267), keep startup and both closed checks. Under the
   **same map guard** as duplicate checking, eviction and insertion, apply the following before
   eviction. Use the existing charged count, with no intermediate unlock.

   ```text
   if map.embedded and (caller is unbound or active != 0 or pending deposit authorities != 0)
       refuse before reservation
   apply existing capacity and report limits
   insert Running / Active row and dispatch index
   ```

   Insertion linearizes success. Shutdown's closed bit under that guard linearizes closure. Preserve
   lock order (map → entry → retention), with no logging, waiting, native work or backend callbacks
   under those locks. Unix `UnixShellExecutor::execute` already uses the wrapper's `reserve`.
   Windows `run_prepared → execute_with_output_using_policy → reserve_pre_creation` already reaches
   the same core after validation and the single commit measurement. Keep both orders and the
   existing pre-acquisition failure path. A worker that loses admission returns `SpawnFailed`, with
   no new charge or native acquisition. A refusal before worker dispatch is an attempt instead.
3. Use `EntryState::charged()` exactly as defined at 527–532. A row blocks if the phase holds the
   barrier, acquisition is unknown, or the owner is not disposed. Scan **all** entries. This covers
   Running, Cleaning, Unresolved, Failed, OwnershipLost, active, reclaimer, quarantine,
   awaiting/depositing, disposing, retained and unknown owners. Even Reclaimed or explicitly
   Abandoned may still be charged. Acknowledgement, report eviction, empty `outstanding()`, returned
   result and lost lookup confer no release. Include synthetic entries for exceptional duplicate
   ownership, even when dispatch IDs match. Keep the 64-charge and twice-capacity report limits,
   normal acknowledgement and backpressure.
4. Close the exceptional late-deposit interval as well. `rollback_if_empty` can remove the row while
   a deposit capability exists. `retain_unexpected_owner` can later restore a missing row or insert
   a second diagnostic. Track outstanding deposit **capabilities** across removal with one
   registry-local atomic counter alongside `CustodyDeposit::register` (including clones) and its
   existing `Drop`. This is an admission fence only, never an extra charge, lease or report.
   Increment before exposure, decrement under the map lock after publication or unused drop. Use
   checked accounting and fail closed on inconsistency. The first link comes from a charged
   reservation, a clone requires a live link, and the last link cannot disappear across insertion.
   Use the existing `Drop` lock order and a checked atomic update at registration. Never introduce a
   new lock on the post-fork path. Read the count in the same locked admission decision and expose a
   read-only count for B. Preserve empty rollback semantics and ordinary registry tests. Only
   confirmed disposal or empty rollback with no remaining publisher permits reuse.

### A acceptance

* Extend `ai/src/exec/custody/tests/{lifecycle,deposits,panics}.rs` using barriers and the fake
  backend. Race two reservations, bind versus existing handles, shutdown versus reserve, rollback
  versus deposit, disposal versus retry and duplicate late deposits.
* Hold a link past empty rollback, then deliver or drop it. Seed acknowledged and evicted charged
  rows under normal fixture pressure before binding. Assert rejection with no new row, no lost
  owner, no eviction on refusal, and reuse after true release. Include unknown acquisition with
  disposed setup, failure/loss without a live lease, retained reader only, multiple custody IDs for
  one dispatch, and clean unacknowledged report pressure.
* Exercise two Sessions with equal local execution IDs. Assert native creation counters stay
  unchanged on refusal on both platforms. Isolate process-anchor tests in subprocesses. Keep
  ordinary parallel admission green.

**Exclusions.** No configurable admission framework, platform policy tuning, new trait methods,
change to native settlement or automatic abandonment. This bound covers one embedded process. It
says nothing about other CLI processes or future concurrent hosts.

## B · Session retirement and process exit

### Keep the last holder observable

After the direct-dispatch change in B, `ai/src/session.rs` pins the executor and prepared request
for a live execution, creates an execution-local `ExecControl`, and keeps `ExecHandle` until poll
or transfer. `cancel`, `reset` and `Drop` call `transfer_execution_to_custody` for the live
execution. Transfer sets cancellation before handing the worker and logger to
`exec/mod.rs::spawn_custody_joiner`. Poll and the joiner recover by `DispatchId` and acknowledge
consumed reports. Reuse these paths. No `PendingApproval` state remains.

There is a visibility gap. `Session::streaming()` only sees the provider receiver.
`CustodyWatch::outstanding()` is true before join completion even when `custody_report()` is empty.
`Session::shutdown_executor` merges reports, so local `Drained` alone cannot prove that this
interval has ended. A missing token lookup can also leave a held barrier with no report.

Add a narrow nonblocking Session query, e.g. `execution_hold(&mut self) -> Option<ExecutionHold>`,
beside `refresh_custody_hold`. Refresh existing acknowledgement/recovery, then project the live
handle, watch, `exec_custody` or `exec_unconfirmed`, retaining execution/dispatch identity and token
where known. Distinguish worker running/pending result, transferring, registry held and
unconfirmed. Use `watch.outstanding()` even without a report. No pending-decision state exists.
Expose no controls, join handles, environment or raw leases. Wrap it inside `Driver` with shutdown
and live-cancellation forwarding.

| Host transition | Action | Reuse rule |
|---|---|---|
| Ctrl+C, timeout, fatal sink error or close | Stop new dispatches, call `Session::cancel` once while active | No turn redispatch by the host |
| Cancel a live execution by ID | `Session::cancel_execution(id)` live branch, then drain outcomes | Preserves whole-turn cancellation; no pending-decision branch |
| Reset | `Session::reset` already cancels and transfers | Keep executor, logger identity and monotonic IDs |
| Replace Session | Close old turn, invalidate UI generation, keep old driver in retiring state | Refuse replacement while the query holds or A is busy. Reattach the same Arc after settlement, with fresh scope and Session identity |
| Process exit | Freeze the owner, run the protocol below | Terminal, never re-enter |

Only one retiring driver is needed. Do not discard an unconfirmed Session on the assumption that the
registry owns its evidence. Actual drop follows retirement or final reporting. Direct Session drop
retains its existing library safety net. The one-shot CLI adds no public reset or replacement
command.

### Remove superseded approval-specific production interfaces (slice B)

Because per-command consent is permanently removed, slice B replaces the pending-decision state with
direct dispatch under the committed-turn capability snapshot and deletes obsolete interfaces rather
than leaving dead approval scaffolding:

| Obsolete production interface | Slice B disposition |
|---|---|
| `ai/src/session.rs`: `PendingApproval`, `PendingApproval` field, `Session::approve`, `Session::deny`, pending-approval branch of `cancel_execution`, `invalidate_pending_approval` approval path, `PollEnd::AwaitingApproval`, `LoggerAttachRefusal::ApprovalPending` | Remove. `finish_shell_request` validates/prepares then performs the single direct dispatch or refusal attempt transition; only live executions remain cancellable by ID; turn cancel/reset/close cancel and transfer live execution. Update `attach_logger` refusal matching accordingly. Preserve identity-before-take, one live execution, refusal evidence and live cancellation. |
| `ai/src/session.rs`: `Outcome::ApprovalRequested`, `Outcome::ExecutionDenied` | Remove emissions/variants; keep `ExecutionRefused`, `ExecutionCompleted`, `AnswerDisposition::DiscardedShell` and `ExecutionCompleted` summaries. |
| `ai/src/exec/mod.rs`: `ApprovalRequest`, `APPROVAL_POLICY`, `ApprovalRequest::from_prepared`, approval projection test | Remove. `PreparedExecRequest` and its pinned fields remain unchanged. |
| `ai/src/context.rs`, `ai/src/client/config.rs`: prompt/doc statements requiring host approval before every request | Replace with capability-authorized autonomous execution wording under committed-turn `SHELL`; no approval instruction or prompt. Update corresponding assertions so shell-disabled prompt remains byte-identical and shell-enabled prompt states the capability contract. |
| `tui/src/app/ai_panel/conversation.rs`: `Outcome::ApprovalRequested` match arm | Remove/replace match arm in the same change so workspace compiles; editor execution UI/enablement remains SE4. |
| Recording producers/tests: `deny` / `invalidate_pending_approval` attempt paths, `denied` disposition emission, approval invalidation/one-shot tests in `ai/src/exec/tests.rs`, `ai/src/session.rs`, `ai/tests/se1_shell_*.rs` and any fixture | Remove approval-specific producers and rewrite state-machine tests for direct dispatch/refusal/identity/live-cancel semantics; stop emitting `denied` (historical logs remain readable as legacy only). Preserve shell-off golden records and all accepted native mechanisms. |

Slice C removes the corresponding CLI consent expectations entirely: no approval prompt/adapter is
added; no interactive-terminal requirement exists for consent. Slice D updates the execution
attempt/start recording rows and acceptance tests to the direct-dispatch producers. These removals
are the expected consequence of the owner policy amendment, not defect remediation.

### Worker handoff failures

Direct dispatch worker creation and the transfer joiner currently use `thread::spawn`. Make launch
fallible with `Builder::spawn`. Install live fields only on worker creation success. On creation
failure record a refused attempt (`refused`, no worker dispatched) and complete the existing
refusal path without leaving an `ExecHandle`, control or result receiver installed. Preserve the
worker handle if joiner creation fails, e.g. hand off via a single recoverable slot owned by the
watch, taken only by a started joiner. Retry transfer from the owner within its budget or report the
held worker. Never drop a live join handle on failed spawn. Keep normal poll's result consumption
nonblocking by checking worker completion before taking/joining if the result channel becomes ready
first. No join of a running worker on the exit thread.

### One finish point

`cli/src/main.rs::main` calls `process::exit(run_invocation(...))`. Locals may drop on earlier Rust
returns, but process exit skips remaining destructors. Neither kind of drop implements the protocol.
Put the finish point **inside the embedded ask route** in `ask.rs`, outside every fallible operation
after owner creation. Keep the owner outside the inner result-returning closure. Use a consuming
`finish` so the driver cannot be used afterwards. Convert recoverable unwinds of the drive to a
failed turn through the same finish point where unwinding is supported. Do not promise cleanup after
abort, forced death or an OS failure.

1. Preserve the answer and original status independently. Stop new turns, replacements and
   dispatches. Invalidate pending UI, cancel any still-open turn and transfer live execution before
   teardown. Do not cancel a completed answer. Include partial attachment, send refusal, cap retry
   failure, provider error/disconnect, emission failure, timeout, interruption, normal completion
   and unwind. Startup, usage, document and preparation failures before ownership require no
   executor shutdown.
2. Start one monotonic cleanup budget at entry to finish. Propose **3 s** for embedded CLI. R2's 2 s
   was illustrative. Unix TERM grace alone is 2 s, then up to 500 ms for KILL settlement and 100 ms
   final drain. Windows inline settlement includes 500 ms plus two 100 ms reader bounds. Recovery
   can exceed the budget. Pass only remaining duration, including zero, to **one**
   `Session::shutdown_executor` via the retained driver. This closes registry admission and cancels
   active controls. If attachment never installed the owner, call the retained trait object's
   `shutdown` once instead. `None` means no executor was called. Never call both after a successful
   delegation, shut down on Session close, or recreate a facade to reopen admission.
3. Within the same remaining budget observe the hold query until the worker/joiner has completed or
   time expires. Stop early for known terminal failure without a progressing worker. Do not call
   ordinary `poll` to drain a cancelled turn, `wait_for_worker`, `wait_for_request_worker`, or join
   a reclaimer. Refresh Session evidence and take the concrete resource view **after** shutdown and
   again after any late publication. Check the pending-link fence before the last resource read.
   Once admission is closed and workers and publishers are gone, no new native owner can appear.
4. Union returned `Outstanding`, current Session reports, charged resources and still-held
   worker/unknown evidence. Key reports by `(custody_id, dispatch_id)`, keep distinct diagnostic
   IDs, preserve last known errors, and identify unconfirmed or reportless holds explicitly. Never
   fabricate a PID, confirmed spawn, zero membership or reclamation. Preserve an `Outstanding`
   decision even if a later snapshot has fewer rows. Treat contradictory or unavailable proof
   conservatively. Clean requires a positive `Drained`, no hold, no publisher and no charged row. A
   pending link without a report is a host-level unresolved condition. Report the count without
   inventing IDs. No automatic abandonment, including at deadline.
5. Emit one bounded summary to stderr and all unresolved rows through enabled ailog (D). Include
   total, omitted count, custody, dispatch and execution IDs, phase, ownership/operation, charged,
   evicted and unknown flags, attempts, age, leader/known member facts, unreclaimed flag and last
   error. Scrub before escaping and clipping. Cap stderr at eight rows and 4 KiB total with a
   reserved omission line. No environment, command echo or unchecked panic strings. Record the
   original answer status separately from host health. Report unresolved ownership honestly even
   when a command exited successfully.
6. Return the preserved answer and computed exit status to `ask_with_prompt`. Replace the shell
   branch's lossy `Result<String, i32>` projection with a local completion carrying both, or wrap
   that result plus health. An `Err(3)` alone would suppress a successful answer. Print the
   committed answer exactly once with existing newline rules, after custody shutdown. Keep
   diagnostics off stdout. Update help and exit-code documentation in `main.rs` and the CLI docs at
   enablement.

| Condition, highest priority first | Exit | Recorded command and answer |
|---|---:|---|
| Unresolved or unconfirmed at shutdown, including interruption or prior error | **3** | Preserve actual outcomes, print an available final answer |
| Clean shutdown after user interruption | 130 | Turn cancelled, preserve any actual worker result |
| Clean shutdown after provider, turn timeout, driver or detected delivery failure | 1 | Preserve independent command status |
| Clean shutdown with final answer | 0 | A nonzero child exit alone does not set CLI status |
| Usage error before ownership | 2 | Existing route unchanged |

### I/O boundary

Replace panicking `eprintln!` calls on this path with fallible writes. Never print or flush under
custody locks. Use one bounded diagnostic writer for embedded stderr with nonblocking submission, an
urgent final-summary slot and a bounded acknowledgement wait (proposed 100 ms shared with D's final
flush). Skip additional writes on failure. A blocked writer must own only its buffer and output
handle, no Session, executor or global stream lock needed at exit. Use direct OS writes to a private
non-inheritable duplicate or a demonstrated equivalent. Do not synchronously retry on the main
thread. No consent/display acknowledgement exists or is required; diagnostic delivery failure
cannot grant, refuse or alter an execution and cannot change exit 3.

A lost diagnostic cannot change exit 3. Measure registry shutdown, retirement and process time
separately. This bounds explicit waits. It cannot guarantee total wall time under blocked answer
stdout, OS calls, scheduling, terminal setup or provider/credential I/O. Document those conditions.
Never hold native cleanup behind a final write.

### B acceptance

* Use isolated CLI subprocesses in `cli/tests/se3_embedded.rs`, bounded outer watchdogs and
  controllable transfer barriers. T-Drained runs a fast command, observes one shutdown, clean
  concrete view, original status and no custody warning. T-Outstanding creates terminal Failed,
  measures deadline plus stated scheduling tolerance, observes 3, report and unchanged
  answer/command.
* Separately cover active deadline, transfer before reserve, completed worker before joiner end,
  missing token, no-row panic, disposition still disposing, evicted retained owner, late recovery,
  and same-ID new Session.
* Cross 0/1/130 with both health outcomes. Exercise all returns above, full undrained stderr, closed
  pipes, failed logger, repeated interruption and Windows facade recreation. Assert zero automatic
  abandon calls, no admission after closure, bounded explicit waits and reuse only after genuine
  settlement.
* Direct-dispatch/removal coverage: successful autonomous dispatch without any prompt/input;
  noninteractive/piped eligible embedded ask executes; malformed/no-executor/busy/refused paths
  record attempts and start no worker; live cancellation still works; removed approval APIs and
  `denied` emission are absent; historical `denied` fixtures remain readable only as legacy.

**Exclusions.** No daemon stop changes, editor close policy, detached execution, persistent
background worker, new reaper or abandonment UX.

## D · Recording, storage and degradation

### Reuse the recording path and resolve mode-dependent defaults

`ask.rs::attach_cli_logger` and `session_driver.rs::LogSetting` already bootstrap after directory
creation, register the key and attach `Arc<AiLogger>`. Session shares the revisioned `SecretSet`
and registers resolved keys even with logging off. Reuse that existing logger and recording format;
no second logger, separate agent logger or host copy of execution events is introduced. Keep this
sequencing, including no credential lookup just for a failed logger. Use an embedded mode of
`ai/src/ailog.rs`. Leave other hosts byte-compatible and preserve shell-off golden records when
logging is resolved off.

**Effective logging policy (before Session initialization and first provider request).** Replace the
boolean opt-in assumption with an explicit tri-state/effective resolution distinguishing:

- **Unspecified configuration** (for example absent `log_dir`): apply the mode default.
- **Explicit enable** (`--log`, retaining existing CLI semantics): enable regardless of effective
  capabilities or generation-only `gev -c`.
- **Explicit disable** (blank/empty `log_dir` with no non-empty destination override): disable even
  for an ask with effective SHELL. Preserve existing warning/diagnostic behavior for an explicit request that cannot
  resolve a destination.
- **Explicit destination** (non-empty `log_dir` or non-empty `GEV_AI_LOG_DIR`): preserve existing
  destination precedence (`GEV_AI_LOG_DIR` beats `ai.toml` `log_dir`). A destination alone does not
  opt in a default-off invocation. It supplies the destination when recording is requested.

Resolve the invocation's effective SHELL capability **before** Session construction and the
first provider request. Effective SHELL enables recording by default for an embedded ask.
Generation-only routes (`gev -c`) remain off by default under every profile. Resolve the effective
setting before Session initialization and attach the private logger before the first provider
`send`. Record default-on sessions even when no command or fetch
executes (session/turn/provider records still exist). Logging failure degrades recording only: it
must not prevent an otherwise eligible execution, alter refusal/capability decisions, change the
command/answer result, or compromise cleanup/custody. Keep recording bounded and asynchronous per
the writer below.

| Existing producer and record | Required production behavior |
|---|---|
| `finish_shell_request`, `refuse_shell_attempt`, direct-dispatch pre-spawn failures, live `cancel_execution` pre-dispatch refusal → `write_execution_attempt` → `execution_attempt` | Exactly one per non-dispatch with envelope, turn, execution ID, `executed: false`, `refused`/`malformed` and reason. Include no executor/scope, malformed/validation, invalid cwd, busy/live/retiring, cancelled-before-dispatch, stale/invalidated and exhausted paths. No `deny`/pending-approval path and no new `denied` emission; historical `denied` records remain legacy-readable. Duplicate/late decisions do not exist. |
| Direct-dispatch worker (`Session` replacement for `approve`) → `write_execution_start` → `execution_start` | Commit once before invoking the executor, at worker creation success under the committed-turn capability authorization. Worker-creation failure records an attempt, not a start. Preserve session/turn, execution ID, `origin_turn`, completed `origin_request`, scrubbed verbatim command, dialect, executable, effective cwd, timeout and clamp. `process_started: false` denotes dispatch without spawn confirmation. No second start or inferred successful spawn. |
| `poll_execution_result` **or** `spawn_custody_joiner` → `write_execution_end` → `execution_end` | Exactly one end for a committed worker, including recheck failure, cancellation, panic and late transfer. Preserve outcome, known exit code, total duration through inline cleanup, raw observed bytes, sanitised produced/retained/omitted bytes and lines, redactions, cleanup, capture and artifact status. Keep cleanup independent of exit and later registry progress. |
| `AiLogger::{turn_end,amend_fields,execution_*}` | Existing attempt/execution counts and duration totals, late `turn_amend` and end/attempt idempotence stay. Preserve an unmatched start as interrupted/unknown on replay. Never fabricate a terminal result at host exit. Agent-mode sessions with no command/fetch execution still record their normal session/turn/request/response lifecycle from initialization. |
| B finish → new additive `AiLogger::execution_shutdown` | On unresolved exit record structured host health with original answer status, exit 3 and every unresolved row, including late or synthetic ones, correlated to the session and originating turn where known. Use bounded per-row records and a summary, independent of the stderr cap. No mutation of earlier records. |

### Gaps on real dispatch

1. `exec/mod.rs::write_execution_end` currently writes counts and `artifact_status: "none"` only. A
   later request body can incidentally contain the observation but may never exist after
   cancellation or redispatch refusal. Add a bounded scrubbed observation directly to the **existing
   end event** in embedded mode, plus additive stream facts from `ExecResult::stream` and
   signal/detail when available. Keep `capture_status` as excerpt retention. Record stop, EOF,
   discarded observed bytes and possible missing bytes separately. Incomplete capture gives lower
   bounds. Do not invent raw line counts. Preserve existing field names/types and the SE1 mock-mode
   `none` pin.
2. Share Session's terminal normalization, current-secret revision check, whole-string redaction and
   observation formatting with the joiner before persisting text. Transfer only missing context
   (dialect, cwd, shared secret set) via `ExecHandle`, reusing its limits, revision, identity and
   logger. The joiner currently logs the joined result directly. Never feed its late observation
   back to a cancelled turn. Scrub diagnostics, command, paths, assembled excerpt and custody errors
   before clipping or serialization. Withhold unsafe truncated text if attestation is absent or
   secret revision changed. Keep structural JSON scrubbing and sum event-level replacements with
   existing result redactions (`write_event` can currently overwrite the count). No raw hashes,
   temporary copies on disk, output chunks or persisted progress. For embedded shell requests review
   `request_start`'s pre-scrub body fingerprint too. Fingerprint only the exact scrubbed payload
   when safe, label its basis, and omit unavailable evidence. Preserve shell-off behavior.
3. `OutputLimits::default` caps collector text. `format_execution_observation` adds framing, escapes
   and truncation notices afterwards. Enforce **50 KiB or 2,000 lines, whichever comes first,
   including notices** on the final model/log rendering. Reserve space for the truthful summary and
   notice, split remaining text 25% head / 75% tail on UTF-8 boundaries, and re-scrub assembled
   seams after escaping. Reconcile final excerpt counts and any presentation-only omissions without
   changing raw or drain facts. Preserve the 256 KiB cumulative observation check and must-answer
   path. No new tool counter. Keep stdin EOF, one merged stream, replacement decoding, control
   sanitization, bounded collector and coalesced progress ≤10 Hz. Leave the CLI on the null progress
   sink.

### Spill decision and accounting

**Omit spill in SE3.** The accepted native path delivers bounded excerpts and droppable snapshots.
Neither is a lossless artifact feed. There is no existing bounded, privately created,
quota-accounted sink proving redaction at arbitrary write and cutoff boundaries. Adding it would put
new work on the drain path. Use SE0 A7's explicit fallback
`artifact_status: "omitted_redaction_unavailable"` on the embedded recorded end, no artifact path or
payload reference, and the bounded scrubbed observation above. Logging resolved off creates no
harness directories, spools, output files or persistent records. Agent-mode default logging creates
only the existing private session/event/payload records through the bounded writer; it does not
create spill artifacts. Logging initialization/write failure degrades to unavailable/partial
without preventing an eligible execution or compromising cleanup/custody/result.

`AiLogger` owns the spill budget. The specification ceiling remains **8 MiB per command**. Allocate
**0 bytes per command and 0 bytes aggregate across sessions/processes per log root** because there
is no spill writer. The proof is zero spill creates and zero spill writes, including on failure.
Existing `events.jsonl` and request/response/retrieval sidecars have independent retention and can
accumulate. Measure their actual growth over repeated maximum turns in E. Include the bounded inline
observation in that measurement. No automatic deletion of user logs. A positive spill quota requires
a subsequent reviewed change based on those measurements, with atomic cross-process reservation
before creation, actual sanitised byte charging, partial-file/crash reconciliation and release on
verified deletion. Never infer disk availability from H4.

For any future writer the 8 MiB cap applies to persisted scrubbed bytes. Continue draining and count
discarded excess. Require at least longest registered secret minus one byte of carry across every
write boundary and protection at cutoff and head/tail seams, final whole-text scrubbing, private
exclusive no-follow creation, explicit partial/unavailable reasons and no raw fallback. The existing
`BoundedCollector::with_redaction`, `StreamingRedactor` and Session revision checks already protect
bounded evidence. They do not establish those spill guarantees.

### Keep disk out of cancellation and settlement

`AiLogger::write_event` writes and flushes under `Mutex<Inner>`. `write_payload` opens and writes
there too. The provider worker records `request_end` before sending Done
(`client/transport.rs::run_request`). A blocked file can therefore stall dispatch/start, transfer,
`Session::cancel`, secret access or logger drop even if only the new end record is queued.

* For all embedded CLI logging (default-on sessions with or without executions, explicit `--log`,
  and embedded shell logging), isolate **all** file operations behind one ordered, bounded ailog
  writer. Bootstrap the private destination before session initialization/attach or before the
  first provider request, with a bounded readiness wait or disable logging with a diagnostic.
  Preserve create-before-key lookup. Keep state transitions, once-only claims and aggregation in
  memory. Submit scrubbed event data and associated optional sidecar as one ordered unit. The file
  owner never holds the producer mutex, secret lock, worker handle or Session. Resolve references
  only after successful sidecar writes. On failure emit a null reference and count the error. Do not
  claim persistence on enqueue.
* Initial in-memory limits to test are 64 queued units and 4 MiB of encoded data including in-flight
  buffers, with 8 slots and 1 MiB reserved inside those limits for lifecycle/health evidence.
  Enforce both by checked reservation before copying, bound serialization scratch and oversized
  payload handling. Prefer omitting sidecars first. Preserve FIFO start-before-end, use nonblocking
  submission and expose overflow or writer failure through error counts and a best-effort
  diagnostic. If a start cannot be queued, mark the recording incomplete and suppress an orphan end
  on disk. Stop appending to a partially written JSONL line. Keep logical end delivery and
  aggregation independent of disk success. Never retry an execution, allocate an unbounded backlog
  or count a logging failure as custody. A start accepted before execution is written in order as
  soon as the writer can run. Require live visibility during a held command on a healthy sink. No
  synchronous durability guarantee under failure. Logging initialization, attach, overflow or
  write failure must not prevent an otherwise eligible capability-authorized execution, change the
  answer/command outcome, or delay/compromise cancellation, cleanup or custody.
* Retain the logger through transfer, then offer shutdown records and once-only `session_end` after
  available late ends. Bound flush acknowledgement by B's shared I/O allowance. Make the embedded
  logger's final drop nonblocking. A timed-out writer may lose trailing records. Report incomplete
  logging when possible. No synchronous file fallback, unbounded join or further producer access to
  a blocked file.
* `create_with_id` currently creates directories recursively and appends events. `write_payload`
  uses create/truncate. Unix creation modes alone cannot prove exclusive, symlink-safe output. For
  all embedded CLI logs (effective-SHELL default and explicit `--log`) create a
  fresh private session directory and payload directory under a validated root, reject collisions
  and link/reparse traversal, hold directory identity through child creation, exclusively create
  files and keep the event handle. Use directory-relative no-follow creation and 0700/0600 on Unix,
  protected user access and verified non-reparse directory handles with exclusive creation on
  Windows. Preserve a pre-existing base's permissions. If safety cannot be established, degrade
  logging before writing. Use existing platform bindings and private-file helpers where applicable.

### D acceptance

* Extend `ai/src/ailog.rs`, `exec/collector.rs`, `ai/tests/se1_shell_*.rs` and real embedded
  integration tests. Parse JSONL and every referenced payload. Pin every row above, exact ordering
  under a held worker, late cancellation/amendment, preserved outcomes, unchanged shell-off golden
  records when logging is resolved off, and zero files with logging off.
* Pin logging resolution before Session initialization and the first provider request.
  Asks with effective SHELL default to on even without a command. NEED-only asks and `gev -c`
  default to off. A leading `--log` requests recording. Blank `log_dir` disables recording
  unless a nonblank environment override wins. Verify `session_start` precedes the first
  request and is visible before any tool result.
* Verify logging failure (creation/bootstrap/attach/queue/write/stall) never prevents an eligible
  execution or alters answer/command/custody/cleanup, and cleanup remains independent of a blocked
  or failed logger.
* Split secrets at every chunk, UTF-8, escape, cutoff and assembled seam, including overlapping,
  short and JSON-sensitive values, late registration and untrusted executors.
* Exercise incomplete drain versus retention truncation, maximum framed output and >8 MiB streams.
  Measure peak collector, redactor, queue and writer memory. Verify zero aggregate spill across
  concurrent CLI processes.
* Inject collisions, symlinks/reparse points, permission denial, disk full, quota denial, short
  writes, failed flush, saturation and a permanently stalled writer during request, start,
  cancellation and end. Assert no raw persistence, no broken references, explicit degradation where
  writable, unchanged command result, bounded control latency and independent cleanup.

**Exclusions.** No positive spill allocation, full-output guarantee, log rotation, new storage
service, Gevh importer, new provider wire format or general migration of other hosts' loggers.

## C · Embedded ask only

## Forward compatibility — Live CLI progress

SE3 must preserve the ability to implement a live CLI progress renderer after shell execution integration is complete.

The CLI must be able to observe session activity incrementally while an agent turn is running, rather than receiving only the completed turn result.

Preserve or expose existing event boundaries for:

- Turn start and completion.
- Model request and response.
- Tool invocation and completion.
- Shell command identity, result, exit status and duration.
- Provider-reported token usage.
- Steering within an existing turn.

Event observation must not depend on session logging being enabled.

Preserve consistent event semantics across embedded and daemon execution. Do not introduce a separate agent loop for CLI presentation.

Keep execution and presentation independent. The session engine must not own terminal formatting, progress phrases, Git inspection or file-read summaries.

Do not implement the progress renderer, Git modification detection or command summarization as part of SE3.

Inspect existing event and transport capabilities before introducing new interfaces. Avoid speculative abstractions or unnecessary protocol changes.

Report any SE3 design decision that would prevent incremental observation or require substantial execution-engine changes to support it later.

### C1. Establish reachable launch boundaries before attachment

Use [H-E2's reachability
findings](../tasks/archive/eval-se2-h-e2-host-safety-1222-2123.md#7--reachability-and-deferred-launch-work)
and the actual candidate call graph. At the implementation checkpoint recheck the locked normal
dependency trees on Windows, Linux and both macOS targets, including macros, native helpers, worker
threads, credential resolution on redispatch and any new UI calls. Run
`scripts/check-windows-launchers.py` with its positive control. It is a tripwire. A reachable launch
needs the platform control or proof of non-overlap through the **last** inheritable
handle/descriptor window, including retained owners. If that proof fails, leave that target
unattached.

| Path from the CLI process | Existing protection and required disposition |
|---|---|
| `main.rs::main → update::transaction::startup → run_invocation → ai_route` | Startup precedes route selection. Keep recovery, install, update and management returns outside ownership. Recheck new helpers on this common prefix. Test-only process fixtures are separate. |
| `ask_with_prompt → build_turn → document.rs::build_file_document → run_rrg_outline → run_rrg_process` | Completes before provider setup. Windows uses selected absolute rrg and restricted Hidden launch. Unix keeps null stdin, separate captured pipes and concurrent drain. macOS acquires `gev_ai::spawn_gate` over spawn, releases before wait. Keep hash/line validation and plain-text degradation. NEED uses the in-memory snapshot. |
| `prepare.rs::prepare_for_backend → setup.rs::{first_run,prompt_for_key} → prompt.rs` | Setup ends before binding. On Unix crossterm 0.29 event processing can invoke ungated `tput` on SIGWINCH after size lookup fails. Prove no event reader survives setup, including on raw-mode restoration failures. If terminal state is uncertain, skip attachment. Keep crossterm event/size calls out of C3. Model picker returns on a separate route. Never hold the macOS gate across a prompt or `Command::output` wait. |
| `gevcard/policy.rs::installed_store → keyring.rs`, logger bootstrap, `Session::send/dispatch → resolve_request_key` | Linux keyring 4.2 → Secret Service → zbus 5.19 may spawn a transport via a session address selecting `unixexec`. Key reads can recur after an execution. Treat this as a real dependency launch outside shell custody. Verify Linux atomic CLOEXEC creation/lifting, handshake exclusion, targeted child waits and absence of a foreign reaper under that transport. Establish platform-specific backends for macOS/Windows. If a dependency can bypass the required protection, refuse attachment for the affected configuration without switching credentials. |
| `Session` direct dispatch → `ShellExecutor::execute` | Only shell launch. Keep Windows suspended restricted handle list, private job, assignment before resume, no breakaway, hidden console and overlapped reader. Windows discovery verifies files/layout/version without a shell probe. Keep Unix registered fork, `setsid`, handshake, signal reset, stdin EOF and merged output. Linux uses atomic CLOEXEC and fail-closed `close_range`. Darwin uses the shared creation gate through fork, parent closure and child-table bound grant. No general host wait/reap, SIGCHLD ignore or `SA_NOCLDWAIT`. Preserve `sigchld_disposition_supported` and the lost-ownership path. |
| New dispatch/refusal, interrupt, reporting and recording paths | In-process/native handling and writes only; no consent prompt or input adapter. No pager, helper, prompt shell, resize subprocess or signal-handler launch. Mark any new descriptors/handles private at creation or participate in the existing gate for the creation window. On Windows ordinary reachable launches use `gev_ai::launch` with restricted inheritance. |
| `extensions.rs::run_alias/run_registered/spawn`, open/new/ext | Successful delegation returns instead of asking. Preserve reviewed Windows Parent restricted launch with grant-specific environment and macOS gated `posix_spawn`. No general Unix extension forward-hardening work. |
| Daemon client, management, server and editor | `--session` and `--detach` select daemon or conflict with explicit embedded. Daemon startup/restart, macOS `/bin/ps`, detached Windows launch, startup stdio/handshake exclusion and concurrent log-open refusal remain separate. Editor Git in `tui/src/repo.rs` runs in a separate binary. Revisit only if those routes become reachable in this owner process. |

### C2. Compose only a fresh, eligible ask

1. `main.rs::ai_route` already selects backend and command generation. Enter the new composition
   from `prepare.rs::dispatch_after_prepare` for an **embedded ordinary ask** with effective
   `cfg.capabilities.shell`. Preserve default false. `command.rs` also calls `ask.rs::run_turn` and
   daemon uses `Driver`. Neither shared construction nor a shell-enabled profile alone may install
   an executor. Keep `CliCommand`'s `turn_shell_enabled` veto, generation dialect precedence,
   cleaner and clipboard. Keep daemon v8 unattached and its explicit no-executor refusal, including
   retained/detached turns. No new IPC variants. Resolve the mode-dependent logging policy from
   effective SHELL before Session initialization and the first provider request per D.
   Generation-only `gev -c` defaults to off.
2. Preserve `verify_fresh_before_dispatch` with the invocation's selection, checked state, fresh
   profile resolution and `client/config.rs::freshness_change`. Keep all existing security fields
   and precedence, including effective NEED and SHELL. Prepare any slow host prerequisites before
   the last check, or repeat that same check immediately before first `send` if setup intervenes.
   Reuse the checked snapshot for the exclusion names below. Check again before a soft-cap retry if
   it can yield to host interaction. A mismatch sends zero requests. Do not reread capabilities for
   committed turn redispatch or execution authorization. `turn_capabilities` remains authoritative
   until the next turn. A profile edit does not revoke an authorized/running command.
3. Do **not** require an interactive terminal, TTY stdin/stderr, consent surface or confirmation
   input. Explicit effective `SHELL` enablement authorizes autonomous execution in the embedded
   ordinary ask even with piped or redirected stdin/stdout/stderr; no input is consumed to obtain
   consent and no fallback to a controlling terminal exists. Preserve independently necessary host
   safety prerequisites (supported target, launch/credential/descriptor safety, setup state where
   an interactive setup event reader could overlap a launch). For an ineligible/unsupported scope
   leave executor **and** scope absent. Emit a bounded stderr diagnostic at the fallback decision
   that states SHELL is enabled but execution is unavailable and gives a safe reason, even if the
   model proposes no command. Distinguish this from the default-off route. Preserve the
   executor-free ask, effective SHELL, D recording and Session's typed refusal/observation for a
   proposal. If partial composition fails after owner creation, finish via B without sending under
   a partial setup.
4. Pin absolute invocation cwd (never document parent) and one `vars_os` snapshot. Use the same
   checked configuration inputs as the freshness gate to enumerate managed credential **names** in
   gev-ai. Include the selected `api_key_env`, built-in default, flat and named providers, shadowed
   definitions and state fallbacks (`AiProviders::from_toml_str`, `all_definitions_from_toml_str`,
   `AiSlice.providers`). Trim and deduplicate names using platform comparison. Fail closed for an
   unreadable or ambiguous exclusion source. Do not load unrelated key values. Set
   `ExecScope.credential_vars`. Session already adds the active name, which alone cannot cover other
   providers.
5. On Windows omit inherited drive-current-directory pseudo-entries such as `=C:` from the **shell
   source** before preparation. Keep the shell encoder's rejection of invalid ordinary names, NUL,
   invalid UTF-16 and duplicates. Preserve the separate extension inheritance contract. Reuse the
   platform
   `prepare_shell_and_env(ShellSelection::Auto, source, exclusions, DETERMINISTIC_ENV_ADDITIONS)`.
   Supply the resolved shell, identical source snapshot and exclusions to `ExecScope::new` and
   `attach_exec_scope`. Verify Session's existing `build_child_environment` produces the identical
   prepared map. Avoid a second independent policy or lookup. Keep PATH, activated venv/Conda,
   PYTHONHOME and intentional tools, strip shell-init/behavior, exported functions and supervisor
   internals, apply deterministic additions then enumerated credential exclusions **last**,
   case-insensitive on Windows. No wildcard secret filtering or implicit environment merge.
6. No new ask selector. Automatic discovery prefers Bash then sh on Unix, verified native Git Bash
   then PowerShell 7 on Windows. The mapping for an explicit selection is `Bash → Bash` on supported
   platforms, `Sh → Sh` on Unix and `PowerShell7 → PowerShell7` on Windows. Refuse unmapped cmd,
   zsh, fish, WSL and unsupported target combinations. PowerShell 5.1 remains generation-only for
   `gev -c`. Do not feed parent-shell guesses or `-c --shell` into execution. No fallback after
   explicit failure, recheck failure or execution. Retain actual transport limits, private Git Bash
   runner and encoded pwsh transport. The 128 KiB proposal ceiling promises no platform capacity.

### C3. Autonomous dispatch, cancellation and time

Factor `session_driver.rs::Driver::drive` into one private loop with an optional embedded
interaction borrowed for the drive. Keep its public-to-CLI wrapper and daemon callers unchanged. Use
a private embedded entry from `ask.rs` to supply interruption and completion status; there is no
per-command decision callback or input adapter. `Output::apply → AnswerSink::apply` currently
ignores execution events. Process the ordered `Session::poll` batch on the driver thread, preserve
`DiscardedShell`, and handle refusal/completion events before waiting for the next provider event.
Continue polling deferred outcomes after refusal. No parsing of deltas, reasoning, output or raw
assistant text in the host.

* **Autonomous dispatch and refusal reporting.** Session dispatches directly from the committed-turn
  capability snapshot as specified in B; the CLI never prompts, stages approval, reads consent or
  binds a decision UI. On `ExecutionRefused`, malformed-attempt observations and `ExecutionCompleted`
  summaries report bounded diagnostics to stderr (reason, execution ID where available, dialect/cwd,
  outcome, cleanup/capture uncertainty). Escape control characters/bidirectional overrides/newlines
  and scrub registered secrets; no environment or secret list is exported to CLI. A refusal leaves
  the model a bounded observation and allows a final answer; it never loops on a prompt. Preserve
  Session's identity-before-take rule and single direct-dispatch worker creation; the same command
  in a new completed response gets a new ID and independent authorization under that turn's
  capability snapshot. At worker start keep cancellation, cwd and executable existence checks and
  platform validation without substitution. Same-path replacement remains undetected. No
  command-text deduplication or automatic retry. No warning/consent card is required.
* **Cancellation and interruption.** Replace `ask.rs::run_turn`'s `|| false` for the shell path with
  a scoped interrupt latch. Install before the eligible drive and keep through shutdown. Unix
  SIGINT and Windows `SetConsoleCtrlHandler` for Ctrl+C only set a process-safe atomic flag. No
  locks, I/O, Session calls or exit in a handler. Keep Unix ISIG and Windows processed Ctrl+C
  enabled where terminal input is used, or map an explicit Ctrl+C input event to the same latch;
  piped/noninteractive sessions still handle process signals. Restore prior handling on
  completion. Poll the latch before send/retry, around poll batches, around dispatch/cancellation
  handoff and during any host display/wait. On interrupt call whole-turn `Session::cancel`, transfer
  through `ExecControl`, return 130 subject to B. Repeated signals are idempotent. Check the latch
  again between a terminal result and any subsequent host action. Session may already have
  redispatched during `poll`. Cancel that active provider request too. If a spawn races cancellation
  use actual supervisor evidence. Unix may run briefly. Never claim a cancelled command could not
  have run.
* **Timeout accounting.** The present 300 s `TURN_TIMEOUT` spans the whole driver loop and the timeout
  branch only emits `TimedOut`. For this route charge a cumulative 300 s to provider waiting (and
  any host non-execution waiting such as interruption/event handling), pause while a dispatched
  worker runs through its terminal result, then resume the remainder. Use monotonic elapsed time,
  no per-redispatch renewal. On expiry cancel the turn before emitting failure, including while a
  provider request or dispatch transition is pending. Preserve independent 120 s default / 600 s
  clamped command deadline plus separate grace, drain and reclamation. Preserve ordinary and daemon
  timeout behavior. A Ctrl+C observed with expiry wins. Map cancellation explicitly since current
  `Output::finish` collapses failure to 1.
* **Reporting.** Report refusals and `ExecutionCompleted` summaries to stderr, including independent
  cleanup, incomplete capture and uncertainty. No live output UI required. Only the committed final
  answer reaches stdout. Keep four NEED fetches, sixteen SHELL attempts, the observation budget,
  strict delimiter arbitration and must-answer semantics in Session. No second parser, agent loop or
  provider protocol.

### C acceptance

* Exercise the test-only composition first. Once the launch eligibility, ownership and safety
  proofs pass, wire the same composition into the real CLI and exercise the normal production
  build locally within C. With the existing explicit SHELL configuration, prove autonomous
  execution and result feedback using a local provider fixture. Cover disabled-by-default
  behavior and the enabled-but-unattached diagnostic, including an ask with no command proposal.
  Verify the executor-free fallback and typed refusal on a proposal. Local native verification
  and independent evaluation remain C development gates.
* Extend `cli/src/tests.rs` and `cli/tests/se3_embedded.rs`. Script the real driver with a blocking
  local provider fixture, injectable clock, terminal and executor counters. Cover fresh/default
  equivalence and both directions of capability changes before send versus after commit, no
  executor, malformed/mixed NEED, autonomous dispatch with no prompt/input, refusal paths,
  repeated IDs across Sessions, same text on later responses, cancel/supersession, stale paths,
  environment mutation, case variants, `=C:`, excluded PATH or GIT_PAGER, venv and transport
  overflows. Include the effective-SHELL logging default resolved before Session
  initialization/first provider request, and default-off ordinary Q&A/`gev -c`.
* Check silent provider, dispatch worker and redispatch interruption, double Ctrl+C, expiry races,
  a >300 s effective command using a fake clock, queue/display failure and restoration, logging
  failure independent of execution/cleanup, and zero per-command user decisions.
* Exercise real signals on available native development hosts, using terminal input where
  Ctrl+C/interruption requires it. Verify setup resize failure cannot overlap a launch, no consent `tput`,
  credential transport isolation, rrg pipe/EOF behavior, autonomous execution for piped/redirected
  embedded ordinary asks with effective SHELL enabled, and zero execution for `gev -c`, daemon and
  editor. Preserve `cli_delegate::the_cli_source_never_invokes_a_shell`.

**Exclusions.** No approval prompt/adapter/per-command decision, no new profile or CLI execution
switch, no allowlist/risk classifier/approval mode, no persistent shell, PTY, daemon/editor
enablement, cross-job scheduling, unrelated launcher migrations or modification of generation-only
dialect behavior.

## E · Integrated verification and enablement

Build the candidate on the accepted lineage with the production route already exercised locally
in C. Repeat verification against the exact production candidate across the full platform matrix,
including outstanding macOS coverage from earlier slices, and run the authorized real-provider
smoke before release acceptance. A hidden environment toggle, test hook or alternate executor
must never enable a shipping binary.

| Gate | Required evidence |
|---|---|
| Local deterministic | Run A–D fault matrices first. Use `cargo test --locked --manifest-path ai/Cargo.toml --all-targets` and the corresponding `cli/Cargo.toml` command. Include `se1_shell_*`, collector memory, Session/custody tests, direct-dispatch/refusal tests, removed-approval-interface checks, mode-dependent logging default/override/privacy/failure tests, CLI ask, pipes, setup, command, delegate and daemon regression suites. Check the production build without test-support and run the launcher detector. Use isolated roots and child processes for global signal, anchor and fault state. |
| Native Linux and macOS ARM64/Intel | Bash and sh discovery, real autonomous marker under explicit effective SHELL with disabled-shell/refusal paths producing zero marker, Ctrl+C before and during execution, timeout, descriptor inventory and EOF, group cleanup and held-owner refusal. Include piped/noninteractive eligible execution with no consent prompt. Include `se2a3_unix`, `se2h3b_linux` or `se2h3b_macos` as applicable. Preserve Darwin's allocated-slot proof, 65,536-slot refusal, transient descriptor and interrupted bound-read limitations. |
| Native Windows | Verified Git Bash and pwsh, launcher/console regressions, parent input and real Ctrl+C, restricted handles during retained ownership, job settlement, reader reclamation, H4 refusal and sticky shutdown. Include Windows unit groups and `se2b3_windows`. Do not infer physical Ctrl+Break or Windows Console Host versus Windows Terminal compatibility from generated events. Both remain deferred under Plan A1. |
| Process and evidence | Repeat success, early refusal, cancellation, panic and unresolved exit across logging states: effective-SHELL asks default on (including sessions with no command execution), NEED-only asks and `gev -c` default off, explicit enable `--log`, explicit disable `log_dir=""`. Correlate provider bodies, marker counts, custody IDs, stdout/stderr, status, event sequence, counts, disk bytes and worker/descriptor/handle baselines. Record monotonic shutdown duration versus budget and separately process latency with normal, stalled and closed sinks. Use existing deterministic seams instead of sleeps. |
| Real-provider smoke | Follow the opt-in isolation and secret hygiene of `ai/tests/ai_real_provider.rs`. Use an authorized provider, disposable cwd, shell-enabled test profile; no interactive terminal or approval input is required. Request a harmless fixed marker, verify autonomous dispatch (interactive and piped/redirected invocation), and verify the marker reaches a subsequent provider request and final answer. Repeat with effective SHELL disabled/refused (zero execution), malformed/refusal path, cancellation, and a SHELL-enabled ask with no command execution verifying default logging starts before the first provider response, and a NEED-only ask verifying the default stays off. Verify explicit overrides both ways, scrubbed recording and no spill. Report platform, shell, model, revision, observed attempts and timings without keys or private payloads. A provider that never proposes a valid command leaves that command path unverified while still allowing session recording verification. |

### Platform limits to document at enablement

Windows already measures available system commit once before reservation. Refuse below 1 GiB or on
unusable measurement. The per-job aggregate ceiling is half that snapshot capped at 16 GiB, no lower
clamp, with page-granular enforcement. Headroom is advisory. The active-process setting of 256
governs native process creation. System-created infrastructure can increase observed membership and
remains included in job accounting, cleanup and custody. Keep kill-on-close for assigned work and
preserve the observed cause of exit.

Linux and macOS have owner acceptance without equivalent process-count, memory or pressure admission
controls. Existing lifecycle, timeout, cancellation, descriptor and custody obligations remain.
Abrupt Unix death or deliberate group escape can leave processes. No host deliberately preserves or
restarts work.

**Release decision.** Record exact revision, test commands, per-target results, failure evidence and
smoke outcome with the implementation review. Confirm the base's pending CI and packaging results
separately. Require the candidate's platform matrix and independent review of the tested integration
before release. A missing native leg, unresolved launch path, unaccounted owner, privacy failure,
blocked cleanup or absent real-provider evidence blocks release of the affected integration. Recheck
the final route if wiring changes the tested revision. Preserve shell-off (`SHELL` disabled)
defaults, daemon/editor enablement restrictions and the mode-dependent logging defaults after
enablement.

**Exclusions.** No further SE2-H audit, resource-policy configuration, Unix monitoring or
enforcement research, dependency expansion, editor/daemon enablement, approval prompt/adapter or
allowlist/classifier/approval mode, separate agent logger, Gevh playback work or CI dispatch as
part of this design.
