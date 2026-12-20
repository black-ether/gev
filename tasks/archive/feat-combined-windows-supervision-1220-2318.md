# SE2b.1d combined Windows supervision

**Done.** Combined the Windows process and overlapped reader supervisors in one private lease. Pushed `feat/se2b1d-windows-combined-supervision` unmerged. Checkpoints A `b788f83` and B `feb348d` are separate. B is the tested implementation.

**Verification** passed on Windows. All 114 focused tests passed three times in parallel and once serially. Neutral custody passed 20/20, the AI library 516/516 and SE1 shell 44/44. All-targets and Git diff checks passed.

**Limits.** Eight existing SE1 warnings and baseline formatting differences in `windows.rs` remain. No new formatting differences. No shared runtime change, WSL run or CI dispatch. Registered retention and stability remain for 1e.

Archive `tasks/archive/feat-combined-windows-supervision-1220-2318.md`.

Agent Codex. Started 2026-12-20 23:18:42 +08:00. Completed 2026-12-20 23:42:44+08:00.

## Revisions

| Stage | SHA |
|---|---|
| Consolidated shell-execution baseline | `2f05b3678d0bbf4c2ee596f25ff91851a1ae5277` |
| A | `b788f83e8871c1cdbbea0fca9d0297b3dcae12e4` |
| B and final tested implementation | `feb348dfe31ff127ff4aa00972bc77ca2e676931` |

Clean baseline. Verified ancestry of 1b de517d7, 1c 916962b and closeout d5f382a.

- [x] A. Combine Windows acquisition, observation and bounded capture
- [x] B. Verify independent Windows settlement, recovery and panic safety
- [x] Run final regressions and archive SE2b.1d verification

## Ownership transitions established before editing

| Transition | Accountable owner and evidence |
|---|---|
| Prepare | Caller spec holds stdin read (writer already closed), verified common writer and reader with private server, event and pinned OVERLAPPED/buffer. Prelaunch guard borrows the slot and owns admission and idle job. Return failed disposals in slot or deposit admitted residual. |
| Arm | Move job, child ends and entire idle reader together into guarded WindowsLease before suspended creation. Never interpret failure outputs. Immediately record successful process/thread handles. |
| Publish | Same lease in PublishedProcess. Check cancellation/expiry, assign, close child copies, check before resume and close thread. Spec §1.5 requires closure before resume. Request A puts it after assignment, whereas 1b closes before assignment. |
| Run | Only the lease issues and retires one operation. Borrow collector and sink outside it. Store leader evidence separately from capture. |
| Clean | Borrow the lease for a counted attempt. Cache process proof, final capture stop, reader completion and disposal independently. |
| Recover | Transfer the same residual lease through reservation or guard deposit. Retain pinned storage and handles until definitive completion. No old consumers or stale identities. |

## Policy and implementation

`ai/src/exec/windows.rs` owns admission, preparation, suspended creation, assignment, release and custody. `WindowsChildStdio::capture` takes the caller's stdin read end with the writer already closed. The reader prepares a single verified pipe pair under the prelaunch guard. Only the read end of stdin and verified common output writer enter the restricted list. Failed setup preserves the caller slot or admitted deposit.

`ai/src/exec/windows/combined.rs` and `windows/reader.rs` poll the exact leader and pending event together, excluding a persistently signalled event until the operation changes. Waits use up to 10 ms. Each turn permits 16 reads of 8192 bytes, including zero completions. Control checks bracket running reads. Before release cancellation beats expiry. After release an observed leader signal wins, then cancellation, then expiry. A live reader error ends execution as Uncertain. Cleanup cannot change the winner.

Execution stops yield undelivered completions to the sole final drain. Retire before calling the existing BoundedCollector and ExecutionSink. The inline window follows §1.9 with up to 500 ms process settlement, then 100 ms or 1 MiB final drain, then up to 100 ms cancellation/reap. Absolute cutoffs constrain waits and emergency reuse. Authorized backend retries clamp to their own outer budget and never restart capture. Timing describes policy, without kernel or scheduler guarantees.

Cleaning precedes each actual attempt. A single attempt covers both components. Cached observation and direct terminal hooks add zero attempts. Leader signal plus fresh zero accounting with valid assignment evidence proves process settlement. Idle I/O, EOF without an earlier stop, and successful disposal remain separate facts. Reader-only retry never uses the closed job or old sink. Process-only retry never issues reads. Neither accepted cancellation nor accepted job termination establishes proof. Lost identities stay lost while independent valid resources can settle. A panic interrupts delivery and uses borrowed emergency cleanup. A second panic deposits the actual lease before resuming the original payload.

## Evidence

Focused A passed 98/98, focused B passed 114/114. Added 22 Windows cases in `windows/tests/joint.rs` and `windows/combined.rs`. Reused the serialized fixtures, unique scratch directories, suspended native helper, 1c writer and kill-on-close watchdog.

**Native observations** included separate stdout/stderr writes across a redaction boundary, stdin EOF, exit 259, silent and continuous writers, a 48-block stream with bounded retention, cancellation inside a turn and timeout under load. A signalled native leader beat simultaneous cancellation and expiry with pending I/O. A duplicated writer held outside the job allowed data after exit, silent drain expiry and real cancellation. Verified exact 16-read turns, 1 MiB and cap-plus-one counts, protected-close revalidation and no repeated termination after proof.

**Controlled cases** included stalls on real completions and signalled events, forced cancellation and accounting errors, pre-resume cancellation, failed assignment, reader errors, lost identities and injected panics across acquisition, publication, issue, observation, consumption and secondary cleanup. Exercised all four settlement combinations, real pending storage with stable addresses at zero members, late data/EOF, 35 ms outer budget, frozen delivery, cumulative attempts, dispatch lookup and barrier retention. Abandonment was explicit in tests.

**Failures corrected** included an early lost-leader return retaining the parent writer and blocking EOF. That failed fixture left a private deposit visible to two panic tests. Both passed in isolation and together after the fix. Invalidating a protected job identity during revalidation also reproduced false Reclaimed. The combined proof now preserves disposal loss independently for both components.

### Final regression at feb348d

`python tasks/archive/SE2B1C-probes/run.py regression` passed all four 114-test Windows runs (three default parallel, one serial), 20 neutral custody, 516 default AI library and 44 SE1 shell tests. The expected isolated panic helpers passed. `cargo check --manifest-path ai/Cargo.toml --locked --offline --all-targets` passed with eight pre-existing unused-result warnings in SE1. Git working-tree and baseline-range diff checks passed. Direct Rust 2021 rustfmt checks passed for combined, reader and joint tests. Whole-file rustfmt flags 1b formatting in `windows.rs`. Compared baseline and current rustfmt edits with children skipped and found no new differences. No shared runtime changes required WSL.

Windows release AI test executable grew from 11,225,600 to 11,400,192 bytes (+174,592) with `cargo test --manifest-path ai/Cargo.toml --lib --release --locked --offline --no-run`. This includes the new tests. The private supervisor has no enabled host executable.

## Context assessment

The packet matched HEAD and the accepted ancestors. Sections 2–3 and 5–8 located the governing clauses, guards, timing, seams and watchdog. No material stale paths found. The source closes child copies before assignment in 1b. This task explicitly required closure after assignment and before resume. The packet omitted `ai/src/exec/collector.rs`, so I checked its redaction, snapshot and finish interfaces, the custody transfer and terminal hooks, the native helper and exact reader transitions. First production edit took about four minutes from start, including baseline measurement and recording.

## Remaining scope

1e owns registered aggregate retention, failed handoff, capacity, backpressure, reclaimer and shutdown accounting, SE2b-R1 terminal visibility and mixed resource stability. The 1c private deposit can still retain a pending allocation and its handles after explicitly recorded abandonment. It lacks dispatch mapping and capacity controls. Host-wide reverse-inheritance protection remains a host gate. No new dependencies, shell transport, host integration, aggregate experiment or CI dispatch.

## Original prompt

```text
# SE2b.1d — Combined Windows Process and Reader Supervision

## Objective

Combine the accepted SE2b.1b Windows process supervisor and SE2b.1c overlapped reader into one private Windows execution supervisor.

Implement joint resource ownership, coordinated observation, bounded output capture, terminal precedence and independent settlement evidence.

Preserve the accepted behaviour of both components.

## Prepared context

Read first:

`C:\Users\ncode\scripts\gev-docs\context\SE2B1D-CONTEXT-PACKET.md`

Use the repository information, accepted revisions, authoritative specification references, source navigation map, interface contracts and verification infrastructure contained in the packet.

Verify the inspected revision against the consolidated baseline.

Create implementation branch:

`feat/se2b1d-windows-combined-supervision`

The accepted specification and actual source take precedence over the context packet.

Avoid redundant repository exploration.

## A. Joint ownership before execution

Establish a concise ownership-transition table before editing.

The combined supervisor must account for:

- Caller-owned setup resources.
- Child-side stdin and output handles.
- Process and thread handles.
- Private Job Object.
- Reader server and event handles.
- Pinned OVERLAPPED and buffer storage.
- Outstanding I/O operation.
- Process and reader settlement evidence.
- Residual resources awaiting disposal or recovery.

Establish actual joint ownership before read issuance or any potentially unwinding transition that requires both components to remain alive.

Integrate the verified named-pipe writer into the existing restricted child-handle inheritance mechanism.

Preserve the accepted process acquisition sequence:

- Prepare resources.
- Establish accountable acquisition ownership.
- Create suspended.
- Record native acquisition outcome.
- Assign to the private Job Object.
- Close required parent-side child handles.
- Apply final cancellation and deadline checks.
- Resume only after confirmed assignment.

Do not introduce a path where successful process acquisition depends on a subsequent fallible reader-ownership transfer.

Do not rely on successful function return to preserve residual resources.

Any change to the accepted acquisition sequence must have a concrete specification-based justification.

## B. Combined supervision loop

Implement coordinated process and reader observation.

The supervisor must observe:

- Exact leader signalling.
- Reader event and operation completion.
- Cancellation.
- Execution deadline.
- Reader-local capture failure.
- Process supervision failure.

Use bounded waits involving the relevant outstanding reader and leader signals.

Preserve approximately 10 ms supervision slices.

Avoid:

- Waiting on the process while output remains unread.
- Waiting on the reader while process termination or cancellation remains unobserved.
- Busy-polling permanently signalled handles.
- Unbounded read loops.
- Blocking beyond the applicable absolute deadline by repeatedly restarting relative waits.

Preserve the reader work-turn limit of 16 reads × 8192 bytes.

Check control during sustained output rather than only between large batches.

Ensure continuous output cannot starve process observation, cancellation or timeout handling.

Ensure silent output cannot prevent process termination detection.

## C. Terminal precedence

Preserve the accepted terminal decision rules.

Before process release:

- Cancellation takes precedence over expiry.
- Observed cancellation or expiry prevents release.
- Assignment failure remains SpawnFailed when the required evidence supports that classification.
- Uncertain acquisition or release remains conservatively classified.

After process release:

- Observed natural leader exit takes precedence over cancellation.
- Cancellation takes precedence over expiry.
- Freeze the selected terminal reason once established.

Reader failures, later exit observations, cleanup errors and late output must not rewrite the frozen terminal reason.

Do not invent a new terminal precedence policy.

Keep execution outcome, output completeness and cleanup status independently represented.

## D. Output capture and delivery

Integrate the accepted reader with the existing output collection interface.

Requirements:

- Consume completed bytes exactly once.
- Preserve output ordering from the merged stream.
- Retire completed operations before invoking consumers.
- Preserve existing output limits.
- Check control during floods.
- Freeze normal execution-phase delivery at the first applicable stop.
- Permit only the bounded final-drain behaviour authorized by the specification.
- Never resume delivery after the capture stop.
- Account for late discarded bytes without replaying consumers.
- Preserve sticky capture failure and truncation evidence.

Distinguish execution-phase termination from the reader's final capture stop. Do not accidentally eliminate the authorized final drain by conflating these transitions.

A later EOF must not erase an earlier capture failure, truncation or expired drain budget.

Do not implement new artifact storage, logging or redaction architecture.

## E. Coordinated cleanup and absolute deadlines

Integrate process settlement, final output drain and reader cancellation/reap according to the accepted specification.

Preserve the established budgets:

| Operation | Policy |
|---|---|
| Supervision observation | Approximately 10 ms slices |
| Reader work turn | 16 × 8192 bytes |
| Process settlement | 500 ms |
| Final output drain | 100 ms |
| Final drain byte cap | 1 MiB |
| Reader cancellation/reap | 100 ms |

Use absolute deadlines and applicable outer cutoffs.

Do not restart a full cleanup budget after every observation, state transition, failure or retry.

Ensure process cleanup cannot indefinitely delay reader settlement, and reader activity cannot indefinitely delay process cleanup.

Preserve the accepted ordering and deadline relationships from the specification rather than inventing a new aggregate timeout.

Cancellation acceptance is not I/O completion evidence.

Job termination acceptance is not process settlement evidence.

A signalled leader is not sufficient proof that the private job is empty.

An empty job is not sufficient proof that reader I/O has completed.

Do not claim hard kernel or scheduler timing guarantees.

## F. Independent settlement and disposal evidence

Maintain separate evidence for:

1. Process settlement.
2. Reader operation settlement.
3. Output completeness.
4. Resource disposal.

The combined supervisor must support all four settlement combinations:

| Process | Reader | Required behaviour |
|---|---|---|
| Settled | Settled | Eligible for complete cleanup after required disposal |
| Settled | Unresolved | Retain reader ownership and unresolved custody |
| Unresolved | Settled | Retain process ownership and unresolved custody |
| Unresolved | Unresolved | Retain both actual owners |

A pending or uncertain reader operation must prevent Complete/Reclaimed even when the leader is signalled and the job reports zero active members.

Preserve the custody token and execution barrier for unresolved cleanup.

Do not fabricate exit codes, live-process counts, EOF, I/O completion or disposal success.

Preserve truthful OwnershipLost and residual-resource classifications.

Successful process or reader settlement must not erase a disposal failure.

Capture failure alone must not prevent truthful complete resource cleanup when all required settlement and disposal evidence exists.

## G. Combined ownership recovery

Preserve the actual combined lease across:

- Normal execution.
- Inline cleanup.
- Confirmed-acquisition emergency cleanup.
- Published-execution emergency cleanup.
- Reader issue or observation panic.
- Consumer panic.
- Cancellation failure.
- Completion withholding.
- Process identity loss.
- Disposal failure.
- Secondary cleanup panic.
- Transfer to recovery ownership.

All potentially unwinding operations must borrow actual owners or execute under an already-established ownership guard.

Preserve the original panic payload when secondary cleanup fails.

Do not move the sole owner into a protected operation that can unwind.

Do not allow the combined supervisor to lose one component while successfully retaining the other.

The private emergency retention boundary may remain until 1e only where it preserves actual ownership and recoverability.

Do not introduce additional unaccounted global retention mechanisms.

## H. Independent recovery after partial settlement

Preserve positive settlement evidence across cleanup attempts.

When process settlement is established but reader completion remains unresolved:

- Recover the actual reader owner.
- Observe or cancel only the outstanding reader operation as authorized.
- Do not query stale process or job identities.
- Do not repeat process termination.
- Do not invoke previous output consumers.
- Do not retroactively modify the returned execution result.

When reader settlement is established but process settlement remains unresolved:

- Preserve reader completion evidence.
- Do not issue another read.
- Do not restart capture.
- Continue only the authorized process recovery operations.

Preserve unresolved disposal evidence independently.

Cached positive proof must remain usable without repeating the native operations that originally established it.

## I. Custody publication and cleanup accounting

Integrate the combined supervisor with the existing custody contract to the extent required by this milestone.

Preserve:

- Cleaning publication before actual cleanup attempts.
- Accurate cumulative attempt accounting.
- Single actual lease ownership.
- Truthful unresolved publication.
- Existing dispatch identity.
- Execution barrier semantics.
- No automatic abandonment.
- No artificial cleanup attempts for cached observation or terminal disposal.

Do not count process cleanup and reader cleanup as separate custody attempts merely because one authorized combined attempt contains both operations.

Do not redesign shared custody or implement the complete registered retention system.

SE2b.1e remains responsible for aggregate ownership retention, failed-handoff handling, capacity, backpressure, shutdown accounting and SE2b-R1 terminal-retention visibility.

If a required 1d invariant cannot be satisfied without changing the shared custody contract, identify the concrete conflict before expanding scope.

## J. Verification

Reuse the existing process and reader fixtures, native helpers, fault-injection seams and watchdog infrastructure identified in the context packet.

Add focused combined-supervision regressions covering the following.

### Normal execution and output

- Normal leader exit with complete output.
- Distinct merged stdout/stderr data and stdin EOF.
- Silent process.
- Sustained output flood.
- Output larger than one reader work turn.
- Natural exit while reader completion is pending.
- Authorized final drain after process exit.
- Exact exit-code preservation.

### Control and precedence

- Cancellation during continuous output.
- Timeout during continuous output.
- Cancellation and expiry observed together.
- Natural exit concurrent with cancellation or expiry.
- Reader failure before process exit.
- Cancellation before process release.
- Frozen terminal reason despite subsequent cleanup failure.

### Independent settlement

- Settled process with unresolved reader.
- Unresolved process with settled reader.
- Both components unresolved.
- Zero job members with a real pending reader operation.
- External writer retaining the pipe after process settlement.
- Reader cancellation failure and withheld completion.
- Process identity loss with independently recoverable reader ownership.
- Reader-only recovery after cached process proof.
- Process-only recovery after cached reader proof.
- Independent disposal failure after positive settlement.

### Ownership and panic safety

- Panic before and after joint ownership establishment.
- Panic around process acquisition and publication.
- Panic around reader issuance and observation.
- Consumer panic.
- Secondary cleanup panic.
- Actual combined owner retained after failure.
- No premature release of kernel-accessible storage.
- Original panic payload preserved.
- No repeated termination after positive proof.
- No repeated consumer invocation.
- Accurate combined cleanup attempt accounting.

### Bounded behaviour

- Reader work-turn limit under sustained output.
- Control observation during floods.
- Silent writer reaching the drain deadline.
- Drain cap and cap-plus-one behaviour.
- Late data and EOF after the applicable stop.
- Cancellation/reap budget expiry.
- Persistent process accounting failure.
- Permanently signalled leader or reader event without busy-poll.
- Preservation of absolute outer deadlines.

Use native evidence where practical and controlled seams for otherwise unreliable transitions.

Distinguish native observations from injected outcomes.

Do not weaken assertions to obtain passing tests.

## K. Recoverable checkpoints

Checkpoint A — Joint ownership and normal supervision:

- Integrate verified pipe setup with process acquisition.
- Establish combined ownership.
- Implement coordinated observation.
- Preserve terminal precedence.
- Verify normal execution, output capture, cancellation and timeout.

Checkpoint B — Combined settlement and recovery:

- Integrate bounded cleanup.
- Preserve independent settlement and disposal evidence.
- Implement partial-settlement recovery.
- Complete panic-safety and accounting regressions.

Commit each checkpoint after focused verification.

If interrupted, leave the latest completed checkpoint and an explicit remaining-work record.

## L. Final verification

Run one final regression cycle after both checkpoints:

- Windows focused suite, three default-parallel runs.
- Windows focused suite, one serial run.
- Neutral custody tests.
- AI library default execution.
- SE1 shell regressions.
- AI all-targets compilation check.
- Formatting and Git diff checks.

Preserve all previously accepted process and reader regressions.

Reuse existing native watchdogs, unique fixture storage and cached build artifacts where safe.

If shared runtime behaviour changes, run affected Unix regressions on native WSL ext4.

Do not dispatch full CI.

## M. Context preparation assessment

Briefly record:

- Whether the context packet matched the baseline.
- Which sections directly reduced exploration.
- Material stale references or omissions.
- Additional source inspection required.
- Approximate time before first production edit.

Do not reconstruct token statistics during implementation.

## Deliverables

Archive a concise implementation record containing:

- Exact baseline and checkpoint SHAs.
- Final tested implementation SHA.
- Combined ownership-transition summary.
- Supervision and deadline policy.
- Independent settlement and recovery behaviour.
- Native and controlled verification evidence.
- Regression results.
- Remaining 1e obligations.
- Context-packet assessment.
- Exact archive path.

Commit and push the implementation branch unmerged.

## Scope restrictions

No complete SE2b.1e registered retention system.

No aggregate resource-stability experiment.

No Windows shell transport.

No Session, CLI, editor, daemon or gevh integration.

No host enablement.

No unrelated refactoring or new dependencies without concrete justification.

Preserve accepted 1b and 1c invariants.

Stop after implementing and verifying SE2b.1d.
```
