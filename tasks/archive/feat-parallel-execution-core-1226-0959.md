Agent: Pi
Start time: 2026-12-26 09:59:35 +0800 CST
End time: 2026-12-26 10:32:30 +0800 CST

- Outcome: Implemented the NT6 Part 1 parallel execution core on `feat/parallel-execution`: bounded concurrent native SHELL batches, strict profile concurrency setting, concurrent custody registry admission with sibling charges, full cancellation coverage, ordered commit/result replay, and admission/completion-ordered recording.

## Requirements checklist

- [x] Keep loop shape prepare-all serially → concurrent execute → append in order; exactly one provider redispatch after batch drains; no cross-turn parallelism.
- [x] Add profile concurrency-limit setting beside spool inline-limit settings (default 10, range 1..=32, strict load validation on daemon and embedded routes).
- [x] Add parallel-safety sentence to SHELL tool description sent to providers.
- [x] Implement admission in invocation order with limit, queueing within batch before redispatch; never refuse for capacity except full custody registry with nothing running.
- [x] Generalise single-execution fence to bounded set of live executions with per-execution worker, ExecControl, custody charge, collector; executor/logger/scope attachment refusals key off non-empty set or custody outstanding; shared session scope resolved at first use.
- [x] Replace embedded-bound custody registry single-execution refusal so batch siblings hold charges concurrently; specify/test remaining refusals (shutdown, unbound handle, accounting fault, live deposit authorities, uncleared cleanup from earlier batch).
- [x] Capacity handling: no aggregate budget; full registry waits while own batch running; returns error immediately when batch has nothing running and no slot.
- [x] Cancellation covers all execution states (queued-not-admitted, admitted-not-launched, running, finished-but-unsettled, completed-but-uncommitted); signals every live ExecControl, transfers all handles to custody, termination proven per execution; synthetic errors for missing/cancelled slots; no queued command starts after cancellation.
- [x] Per-index result slots; batch has no deadline; result assembly bounding + spool only; recording execution_start in admission order and execution_end in completion order by execution_id/call_id; consumption linkage computed once at drain.
- [x] Tests: concurrent batch ordering; sibling failure isolation; cancel mid-batch across each execution state with one result per call and no queued starts; over-limit batches (12 at 10, 32 ceiling) queue/complete without redispatch; profile setting default/range/invalid/limit 1; SHELL tool sentence; custody accounting under concurrency on both executors incl. full-registry behavior; registry refusals.
- [x] Run gev-ai lib + se1_shell + se1_embedded_log + cli_pipes locally with per-suite counts and runner exit codes.
- [x] One task record in tasks/current/ moved to tasks/archive/ when done; commit changes.

## What changed

- Added `max_parallel_shell_calls` profile setting (`DEFAULT_MAX_PARALLEL_SHELL_CALLS = 10`, `HARD_MAX_PARALLEL_SHELL_CALLS = 32`) to `Profile`, `ProfileChanges`, profile render/template/edit/capture, `profile show`/capture commands, and resolved `AiConfig`.
- Added the parallel-grouping guidance sentence to the provider-visible SHELL tool declaration.
- Replaced Session's single `exec_handle`/single custody watch/single hold structures with bounded live execution, transferred watch, held-custody, and unconfirmed vectors; generalized attachment barriers, progress forwarding, cancellation transfer, custody status/outstanding/abandonment, retirement summaries, and observations.
- Reworked native batch processing to prepare all calls serially in invocation order, admit in invocation order under the profile limit, queue excess calls in-batch, use per-index result slots, drain/commit in invocation order with one redispatch, and synthesize missing-at-drain error results.
- Added executor admission status/preflight hooks (`AdmissionStatus`, `admission_status`, `admission_status_with_pending`), including platform in-flight accounting so capacity queueing cannot be raced by concurrent worker starts.
- Replaced the embedded custody registry `active != 0` refusal with concurrent sibling admission: live Running/Cleaning charges with Active/Reclaimer owners and their own deposit authorities are admitted concurrently; shutdown, unbound handles, accounting faults, stray live deposit authorities, report capacity, retained/depositing/failed/lost/unknown-acquisition cleanup, and earlier-batch uncleared cleanup remain refused.
- Implemented admission-ordered `execution_start` publication and completion-ordered `execution_end` processing, with correlation by execution/invocation IDs and consumption linkage computed once at drain.
- Added/updated tests across `ai/tests/se1_shell.rs`, `ai/tests/se3_a_admission.rs`, `ai/tests/se1_embedded_log.rs`, `ai/tests/ai_native_wire.rs`, `ai/src/profile.rs`, `ai/src/exec/custody/tests/`, `cli/src/tests.rs`, and `cli/src/daemon.rs`.

## How

- Kept the existing native exchange loop: prepare phase validates all slots and builds `PreparedExecRequest`s with the shared Session scope, then the admission loop starts workers while `live < limit`, queues the rest, and retries on poll. Capacity full breaks admission while any sibling is live; with none live it records an error/refused slot instead of waiting. Earlier-batch custody holdings block a later batch, while same-batch siblings continue independently.
- Each admitted worker owns its `ExecHandle`, `ExecControl`, `ExecTicket`, progress mailbox/collector pipeline, description, and completion-order stamp. `Session::cancel` signals every live control and offers every handle to the custody joiner; unrecorded slots receive one cancelled result without spawning queued commands.
- `start_execution` publishes execution starts in admission sequence while workers still write the records (preserving late-start amendments for workers cancelled before entry); Session joins finished workers in completion sequence so execution_end events follow actual completion order.
- Custody registry admission is assessed under the map lock. A sibling is live only when its phase is Running/Cleaning and owner Active/Reclaimer; any other charged row is blocked cleanup. Deposit-authority limits compare total live authorities against those belonging to admitted live siblings, preserving stray-authority refusal.
- Platform executors track in-flight execute calls and pass `live_len - in_flight` as pending capacity to the registry admission check; this reserves capacity for admitted-but-not-yet-reserved workers without adding an aggregate resource budget.

## Verification

Final required suites (run at the implementation working tree):

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; top-level 680 passed, 0 failed, 0 ignored; helper subprocess invocations each reported 1 passed, 0 failed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; top-level 77 passed, 0 failed, 0 ignored; helper child reported 1 passed, 0 failed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 51 passed, 0 failed, 0 ignored.

Additional checks:

- `cargo test --manifest-path ai/Cargo.toml --lib exec::custody`: exit 0; 49 passed, 0 failed.
- `cargo test --manifest-path ai/Cargo.toml --test se3_a_admission`: exit 0; 4 passed, 0 failed (including helper child).
- `cargo test --manifest-path cli/Cargo.toml --bin gev nt6_`: exit 0; 2 passed, 0 failed (embedded + daemon profile validation).
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire shell_declaration`: exit 0; 1 passed, 0 failed.
- `cargo check --manifest-path ai/Cargo.toml --tests`, `cargo check --manifest-path cli/Cargo.toml --tests`, `cargo check --manifest-path tui/Cargo.toml --tests`: all exit 0.

## Left over

- Not pushed or merged (authorization not requested).
- Full CI dispatch not run; only the required local suites plus the additional checks above were run.
- Release binary size before/after measurement was not captured (no new dependencies were added).

## Original prompt
NT6 Part 1 — Parallel execution core: implementation prompt for Pi
Base: feat/agent-cli-usability at 1dbab11 (consolidated reshape HEAD, full CI run 51871585207 green). 

Implement the parallel execution core (NT6 Part 1) in gev, on the new branch 
feat/parallel-execution

A batch is one assistant message's tool_calls array. Keep the existing loop shape — prepare all → execute → append in order — and change the middle step: prepare stays serial in invocation order (parse + validate only; there is no freshness or capability recheck at dispatch), execution becomes concurrent, results are appended to history strictly in invocation order, and there is exactly one provider redispatch, after the batch drains. No cross-turn parallelism. (SHELL is the only native tool; every batch is a SHELL batch.)
Concurrency limit: a profile setting alongside the existing spool inline-limit settings, same strict-validation style. Default 10; accepted range 1..=32; out-of-range or malformed values are rejected at profile load (daemon resolves at dispatch; embedded reads its profile directly). A limit of 1 is valid and runs every batch one call at a time.
Parallel-safety contract: SHELL calls in one batch run independently, but gev does not check whether they interfere with each other — separate processes can still edit the same file or collide during git operations. Do not add collision detection. Instead, add this sentence to the SHELL tool description the model sees: "Calls in one response run in parallel. Only group independent commands; run dependent ones in later responses."
Admission: calls are admitted in invocation order as execution slots free. Calls beyond the limit queue inside the same batch and run before any redispatch — a call is never refused for capacity, except when the shared custody registry is full and the batch has nothing running (see Capacity handling). Individual failures do not cancel siblings. Every emitted call receives exactly one result: a slot somehow missing at drain gets a synthetic error result; on user cancellation, unadmitted queued calls receive cancelled error results without executing.
Execution set: generalise the single-execution fence (exec_handle: Option<LiveWorker>, the execution_active() barrier) into a bounded set of live executions up to the profile limit, each with its own worker, ExecControl, custody charge and collector. Executor/logger/scope attachment refusals key off "set non-empty or custody outstanding", as today. All executions in the set share the session's single scope, resolved at first use.
Also replace the embedded-bound custody registry's single-execution refusal (ai/src/exec/custody.rs:1282-1309 — today it refuses a new execution while any charge is active), so that commands in the same batch can hold charges concurrently. Specify and test what it still refuses, including outstanding cleanup from an earlier batch.
Capacity handling: add no aggregate memory or process budget; total use across executions is not bounded, and concurrency is limited by the profile setting alone. Per-execution custody charges stay as they are. If the custody registry is full, a call waits while its own batch still has commands running. If none are running and no slot is available, the call returns an error result instead of waiting — a slot can stay occupied by another session, or by a command whose cleanup can't be confirmed, and waiting in that state would look like a hang. The registry holds 64 charges and isn't configurable; on Windows it is shared process-wide, on Unix each executor has its own.
Cancellation: Session::cancel signals every live ExecControl in the set and transfers all handles to custody, generalising the single-handle transfer; termination must be proven per execution, as today. Cancellation must cover every execution state: queued but not admitted; admitted but not yet launched; running; process finished but output collection unsettled; completed but not yet committed to history. Invariants: every call receives exactly one correlated result, and no queued command starts after cancellation.
Result assembly is bounding + spool only — there is no redaction or revision tracking anywhere in the path. Per-index result slots; a batch has no deadline (drain waits for the slowest sibling; cancellation is the only early exit).
Recording: execution_start events in admission order; execution_end in completion order, as they occur; correlation by execution_id/call_id, never event adjacency. Consumption linkage is computed once, at drain, when the result messages are appended in order.
Tests (exit criteria for this part):
A concurrent native SHELL batch executes; results land in invocation order.
Sibling-failure isolation: one failing call, siblings complete normally.
Cancel mid-batch: all live executions terminate under custody; queued calls receive cancelled results; exactly one result per call. Cancellation is exercised in each execution state (queued-not-admitted, admitted-not-launched, running, finished-but-unsettled, completed-but-uncommitted), and no queued command starts after cancellation.
Over-limit batch (12 calls at limit 10, and a batch at the 32 ceiling): excess calls queue and complete within the same batch, no redispatch in between.
Profile setting: default 10 when unset; values above 32 and invalid values rejected at profile load on both routes; a limit of 1 executes a multi-call batch strictly one call at a time.
The SHELL tool definition sent to providers contains the parallel-grouping guidance sentence from the parallel-safety contract.
Custody accounting under concurrency on both executors, including the full-registry behaviour: calls queue while the batch has commands running, and return an error result when the batch has nothing running and no slot is available.
Registry refusals after the single-execution replacement: batch siblings hold charges concurrently, and the registry still refuses on shutdown, an unbound handle, an accounting fault, live deposit authorities, and uncleared cleanup from an earlier batch — each tested.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Run the affected suites locally (gev-ai lib + se1_shell + se1_embedded_log + cli_pipes) and report per-suite counts with the runner's own exit codes.