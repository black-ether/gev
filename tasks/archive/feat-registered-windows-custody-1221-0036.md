# SE2b.1e registered custody and resource stability

**Done.** SE2b.1e and SE2b-R1 are implemented at `7869a27` on
`feat/se2b1e-registered-custody`, unmerged. One charge follows each dispatch
through setup, recovery and retention. Acknowledgement, eviction and abandonment
cannot erase retained ownership.

Windows passed all 120 focused tests three times in parallel and once serially,
25 custody tests, 527 library tests, 44 SE1 tests and all-targets compilation.
WSL passed 439 library, 44 SE1 and 103 Unix supervision and custody tests,
including all seven H1/H2 tests. All five 64-iteration campaigns returned to
the warmed baseline. Two deliberately retained leases filled a two-slot fixture
and blocked 64 further admissions.

Git checks passed. AI-wide rustfmt still reports pre-existing differences.
Changed Rust files have no new formatting differences. Full CI was intentionally
deferred. Host enablement and reverse-inheritance protection remain separate.

Agent Codex. Started 2026-12-21T00:36:11+08:00. Completed 2026-12-21T06:39:50+08:00.
Clean shell-execution baseline 12608172cdf064080a15b1d737ca00988856cab8.
git merge-base --is-ancestor passed for aa942bac220763c241094c499c28b3982f082285,
de517d7166d05bcec96ff0065d7e240a307854bb, 916962bcd6798156ed6a6a31af0bbbb5733cc215
and feb348dfe31ff127ff4aa00972bc77ca2e676931.

- [x] A. Bound registered ownership and expose retained terminal leases
- [x] B. Register Windows setup, emergency retention and recovery
- [x] C. Verify mixed native resource stability and final regressions

## Ownership and capacity contract established before implementation

One entry for one dispatch and custody ID (D throughout), including all handles and pinned storage.
64 charges, up to 128 ordinary reports. Report metadata owns nothing.
Map → entry → owner storage. No backend work, waits or callbacks under these locks.
A charge ends only on empty rollback or after both barrier release and successful safe disposal.
Unknown creation has no invented owner. It stays fail-closed. Windows needs one durable
registry across facade lifetimes so recreating a facade cannot reset the budget.

| Transition | Owner and association | Charge | Barrier | Visibility and recovery | Release |
|---|---|---|---|---|---|
| Admission | D reservation | 1 | held | Running, cancel | empty rollback |
| Caller setup | D setup guard | 1 | held | Running, dispose idle or deposit | empty rollback |
| Armed | D guard owns known setup and confirmed outputs | 1 | held | Running, emergency or unknown failure | confirmed empty only |
| Execution | D published lease | 1 | held | Running, cancel | settle |
| Inline cleanup | D supervisor | 1 | held | Cleaning, bounded combined attempt | settle |
| Emergency | D outer guard | 1 | held | Cleaning or Failed, deposit on panic | settle |
| Failed handoff | D returned lease | 1 | held | Failed, quarantine | explicit policy |
| Quarantine | D registry owner | 1 | held | Failed or lost, no retry | abandon and dispose |
| Reclaimer | D queued or worker lease | 1 | held | Cleaning, one bounded attempt | settle |
| Unresolved | D pending lease | 1 | held | Unresolved, delayed retry or final attempt | settle |
| Terminal hook | D core owner | 1 | phase determines | disposing, no second claim | safe success plus release |
| Terminal retention | D core owner | 1 | unchanged | operation and evidence, no retry | none |
| Explicit abandonment | D disposer then core if residual | 1 if retained | released | Abandoned, no retry | safe disposal only |
| Holder acknowledgement | D unchanged | unchanged | released only | report evictable | none |
| Report eviction | D retained owner stays addressable | unchanged | released only | ownership lookup | none |
| Shutdown | all D unchanged | unchanged | per entry | cancel and bounded snapshot | usual proof |
| Registry destruction | Windows durable D core survives facade | unchanged | unchanged | same lookup, no implicit abandonment | empty owners only |

ToolHelp test feature on pinned windows-sys is needed for owner-filtered OS thread counts.
Baseline Windows x64 MSVC rustc 1.100.0, cargo build --release --manifest-path ai/Cargo.toml --lib,
libgev_ai.rlib 9,862,162 bytes before and 9,863,300 after (no host executable in scope).

## Evidence

A. ai/src/exec/custody.rs charges until disposal and barrier release. Entry state tracks
owner location and report eviction. Preallocated quarantine and terminal storage hold
actual leases. Delivery protects messages and pending work through disconnect or unwind.
The concurrent boundary regression admitted two instead of one before the fix.
Windows cargo test --manifest-path ai/Cargo.toml --lib exec::custody:: passed 23/23.

A SHA 2aa9503abf1e145090db18e316f5727f4afb7aa7. At A the ext4 linked worktree passed
23 custody and 17+5+5+18 Unix supervision tests. WSL inherited HTTP_PROXY and no
NO_PROXY. 15 localhost stub tests failed in the original run with HTTP 500. Excluding loopback
passed all 51 se2a3_unix and 7 se2h2_unix tests. The pre-existing dirty native
checkout was preserved. B shared source blob 7a1b36c186a8b2ff4fa4cd6c7e16494f0f456b46
matched in WSL and passed 23 custody tests. Windows --lib exec:: passed 171.

B. In windows.rs production setup now acquires stdin and the verified reader inside
the reservation. Pre-opened stdio is confined to component tests. The armed and
published guards deposit through the same identity. Unknown API outputs stay
uninterpreted. reader.rs has no global deposit. An emergency reader link targets its
own reservation until the core takes the whole lease. The single process registry
outlives facades, preserves shutdown and releases its idle worker. Tests in
windows/tests/registered.rs use a killable child to prove actual pending event,
pinned address and interrupted native close ownership survive facade and worker loss.
Only fixture code can extract retained owners after assertions. Terminal panic
retains payload, text, operation and charge without retry. A successful abandonment
hook can separately report unresolved I/O and keep the whole lease. Both appear in
resource snapshots and ShutdownOutcome::Outstanding. outstanding() stays the H1
barrier view. No host API or Unix adapter changed.

B SHA 0d38337cca979cb827c5aaed7e66f5d7d35d8d9a.

C. tests/stability.rs exercises 64 measured runs with ToolHelp, exact leader and job
witnesses, observed handle and read balances and warmed comparisons. The first
cold comparison was 116→129 handles. Independent warmup isolated a real 128→129
post-drop mismatch. Releasing the anchored worker join handle restored 128/5.
The pre-creation deposit regression also failed before rollback was restricted
to empty Running entries. One overlapping Windows relink hit LNK1104 while
the probe executable was running. Sequential retry reproduced the regression
and all 24 custody tests passed after correction. On resumption the last probe had
passed, no commands were running and both checkpoints and native edits were intact.

Checkpoint C first implementation 98cbdea95dfc4d14153dad59c9de5d97dd7f94de.
One parallel probe saw warm threads fall from 6 to 3 at the last sample, with
handles stable. Exact aggregate equality rejected it. The corrected probe records
owner-filtered thread IDs, requires a subset of the warm set, rejects replacement
threads even at equal totals, checks the worker count separately and still requires
exact handles. Its serial run and Windows library run passed. A separate WSL
watchdog exposed indefinite observation for unrepresentable shutdown deadlines.
Overflow now cancels and takes an immediate snapshot. Finite deadlines include
admission closure and cancellation. Unknown acquisition remains charged after
abandonment even when a separately known setup handle has been safely disposed.

Bound overflow shutdown and verify native thread identities. Focused custody
verification passed 25/25 after the watchdog correction.

## Context assessment

The packet matched HEAD and ancestry. The owner inventory, H1/H2 map, retry
budget, fixture seams and Unix target list saved the most inspection. The source
showed why pre-opened stdio and a process anchor needed explicit lifetime decisions.
The packet did not cover the existing native checkout edits or the proxy, and its
line ranges were navigation hints. Inspected actual close-state transitions,
registered guards, combined loop, disarm/transfer, shutdown, Unix adapter, test
witnesses and worker exit. Consulted the implementation specification, design
evaluation and the custody and 1d carry-forward evaluation excerpts. No optional
historical records needed. First production edit about five minutes after start,
excluding the later usage interruption.

## Final implementation and reproduction

Checkpoint C correction and tested implementation 7869a2732c964987834383959ddab4226afc23d3.
The follow-up archive commit changes only this record and measurement data.
The Windows platform was Windows 11 Home build 26300.10251, x86_64-pc-windows-msvc,
rustc 1.100.0. WSL Debian used Linux 6.6.87.2-microsoft-standard-WSL2 and rustc 1.98.1.
The persistent /home/blacketherjojo/src/gev checkout contained edits in custody.rs
and unix.rs, so the tests used its detached ext4 worktree /home/blacketherjojo/src/gev-se2b1e
and CARGO_TARGET_DIR=/home/blacketherjojo/src/gev/target. The first revision selector
for the last WSL run was empty and Git refused it. The retry used the full SHA above.
Loopback proxy exclusion used localhost,127.0.0.1,::1 for the local stub servers.

### Verification at the tested SHA

Commands used `--manifest-path ai/Cargo.toml`. Windows `cargo test --lib exec::windows::`
ran three times with default parallelism and once with `-- --test-threads=1`.
Also ran `cargo test --lib exec::custody::`, `cargo test --lib`, `cargo test --test se1_shell`
and `cargo check --all-targets`. WSL ran the default library and serial integration
targets se1_shell, se2a1_unix, se2a1_unix_probes, se2a1_unix_reclamation, se2a2_unix,
se2a3_unix and se2h2_unix (44, 17, 5, 5, 18, 51 and 7). Existing unused-result
warnings in se1_shell and unused test helpers in custody remain.
`cargo fmt -- --check` on the AI manifest failed on existing formatting starting in
ailog.rs. Compared rustfmt 2021 output on each edited file to the original
1260817 formatting hunks with child recursion disabled. Both new modules passed
rustfmt --check. No unrelated files reformatted. `git diff --check` passed.

### Mixed campaign

Run `cargo test --manifest-path ai/Cargo.toml --lib warmed_mixed_resource_stability -- --nocapture`.
The killable child in ai/src/exec/windows/tests/{registered,stability}.rs runs
eight independent fixture warmups, eight registry warmups and 64 measured iterations
under a 120 s watchdog. [Raw records](se2b1e-stability-7869a27.jsonl) contain the
SE2B1E JSON payloads grouped by verification run. The first parallel run is
the primary campaign. Other suites repeat it in separate processes. All times are
monotonic microseconds from the start of each execution. The 700 ms policy
bound has a 1 s scheduling allowance for concurrent process creation, Windows
wait rounding and test load. Expiry and external writer drain have lower bounds.
The return snapshot includes independently held witness handles. The fixture
releases these before checking the warmed baseline within two seconds.

| Primary cohort | Count | Evidence |
|---|---:|---|
| Success, cancellation, timeout, assignment failure, 1 MiB flood, silent external writer | 48 | Eight each, one attempt, settled inline |
| Native missing executable | 8 | No child, no invented witness, empty rollback |
| Completion observation withheld then released | 8 | Reader-only reclaimer with zero job members, seven with two total attempts, one with three |
| Unexpected growth | 0 | 496 execution handles closed, including 192 reader handles, 1,096 issued reads retired, zero pending allocations, quarantines or charges at baseline |
| Terminal hook panic, separate cohort | 1 | Real event retained, interrupted close, no second invocation |
| Explicit abandonment with pending I/O, separate cohort | 1 | Real server, event, writer and one stable allocation retained |

All 56 created leaders were live before release or forced assignment refusal.
Post-assignment membership was verified for 48. Leader handles signaled and
independent job queries returned zero at return in all 56. No claim is made
about unowned processes. The assignment refusal and withheld completion
are controlled seams. Native creation failure, pipe I/O, leader and job queries,
cancellation, timeout, exit and external writer observations are real. The
primary warm baseline was 129 handles and six threads, including one reclaimer
and no supervisor workers or joiners. Each sample returned to that baseline.
The post-drop count was 128 handles and five threads. Maximum execution return
was 272.080 ms, decision-to-return 201.321 ms, observed final settlement
603.751 ms including witness sampling. In the separate two-slot fixture
dispatches 81 and 82 took the charge to 2/2 and handles from 129 to 133.
All 64 further reservations were refused. Only the fixture used positive
test knowledge to close/reap after recording retention. It returned to 128/5.

### Residual inventory and limits

- The caller holds a resource-free specification. Admitted setup holds the
  stdin pair, verified pipe, pinned reader and private job until release
  or transfer. Before confirmed success the raw output slot is never an owner.
- Acquisition and published guards, then the protected core, own the same
  handle set. Deferred reader observation never replays the consumer.
  Cached process proof avoids stale job access. Attempt counts cover actual
  inline, emergency, retry and final cleanup. A direct terminal hook adds zero.
- Quarantine and the protected queue retain one charge per dispatch.
  Quarantine has no automatic retry. Retryable custody rotates with 750 ms
  attempts and 250 ms delay. Acknowledgement can evict a report only after
  release. The retained owner remains indexed. No eviction releases a charge.
- SE2b-R1 is covered by neutral release and disposal panic tests, concurrent
  admission and eviction, and native retained-owner probes. Terminal failure
  diagnostics include the operation and panic text independently of phase.
  No automatic abandonment, terminal disposal retry or destructor cleanup.
  Process-lifetime retention costs a bounded slot until exit. Shutdown closes
  the shared Windows registry for the process. No durable crash recovery,
  Windows shell transport, host enablement or reverse-inheritance gate is included.
  Full CI and other Windows editions are outside this local verification.


## Original prompt

```text
# SE2b.1e — Registered Custody and Resource Stability

## Objective

Complete the Windows supervision foundation by integrating actual resource ownership into bounded, accountable custody.

Resolve SE2b-R1 and the deferred retention obligations from SE2b.0 through SE2b.1d.

Preserve accepted Windows process supervision, overlapped reader, combined supervision and Unix execution behaviour.

## Prepared context

Read first:

`C:\Users\ncode\scripts\gev-docs\context\SE2B1E-CONTEXT-PACKET.md`

Use the repository information, revision pins, authoritative requirements, residual-ownership inventory, source map and verification infrastructure contained in the packet.

Verify the consolidated baseline and accepted ancestry.

Create branch:

`feat/se2b1e-registered-custody`

The authoritative specification and actual source take precedence over the packet.

Retrieve historical references only to resolve concrete gaps. Do not reconstruct the entire implementation history.

## A. Ownership and accounting contract

Before editing, establish a concise ownership and capacity transition table covering:

- Admission reservation.
- Caller-owned setup.
- Armed acquisition.
- Active execution.
- Inline cleanup.
- Emergency cleanup.
- Failed handoff.
- Quarantine.
- Reclaimer ownership.
- Unresolved settlement.
- Terminal retained resources.
- Explicit abandonment.
- Holder acknowledgement.
- Report eviction.
- Shutdown.
- Registry destruction.

For every transition identify:

- Actual resource owner.
- Dispatch and custody association.
- Capacity charge.
- Execution barrier state.
- Diagnostic visibility.
- Recovery eligibility.
- Conditions for releasing the capacity charge.

Distinguish actual ownership from report metadata.

Do not create multiple independent accounting systems for the same resources.

Preserve the existing lock-order contract or explicitly establish and verify a replacement where necessary.

## B. Admission and bounded ownership

Enforce the authoritative aggregate ownership budget before acquiring native resources.

The budget must account for every resource-bearing ownership class, including:

- Active and reserved execution.
- Caller setup residuals.
- Armed acquisition.
- Unresolved cleanup.
- Quarantined resources.
- Reclaimer-owned resources.
- Terminal retained resources.
- Resources retained after explicit abandonment.

Use the accepted capacity limits and admission semantics from the specification.

Requirements:

- Reserve sufficient ownership capacity before entering resource-acquiring operations.
- Concurrent admission cannot oversubscribe the budget.
- Duplicate dispatch admission remains rejected.
- Capacity refusal occurs before native acquisition.
- Failed preparation releases capacity only when no associated resources remain.
- Ownership transfer does not temporarily release capacity.
- Retained resources cannot escape accounting through acknowledgement, abandonment or report eviction.
- Shutdown closes admission atomically with respect to new reservations.

A bounded report collection is not a bounded resource collection.

Do not solve capacity exhaustion by silently dropping owners, evicting resource-bearing entries or automatically abandoning executions.

## C. Replace private emergency retention

Replace the unaccounted private Windows process and reader retention mechanisms with registered, dispatch-associated ownership.

Audit every retention location identified in the context packet.

Preserve actual ownership across:

- Setup failure.
- Caller unwind.
- Uncertain acquisition.
- Confirmed acquisition before publication.
- Published execution.
- Failed handoff.
- Reader issuance and observation panic.
- Consumer panic.
- Secondary cleanup panic.
- Interrupted disposal.
- Explicit abandonment.

Any emergency transfer must have an already-established destination and sufficient capacity.

Do not require a new admission reservation after resources have been acquired.

Do not require successful function return to preserve actual residual ownership.

Do not introduce a fallible allocation or ownership transfer that can erase the sole owner.

Preserve pinned OVERLAPPED storage and associated handles while kernel access remains possible.

Eliminate production paths that deposit actual resources into unbounded, unattributed private collections.

Do not replace them with an equivalent global collection under a different name.

## D. Resolve SE2b-R1

Integrate terminal retained ownership into the bounded custody model.

Terminal backend-hook failures must retain actual resources with:

- Dispatch association.
- Custody association where applicable.
- Retention reason.
- Failed operation or hook.
- Available settlement and disposal evidence.
- Capacity charge.
- Diagnostic visibility.
- Recovery or explicit non-recoverability classification.

Preserve the distinction between:

1. Execution settlement.
2. Execution barrier release.
3. Native resource disposal.
4. Continued terminal resource retention.

A terminal hook panic must not reopen an already released execution barrier.

It must also not disappear from resource accounting merely because the execution is terminal.

Preserve the original panic payload and existing terminal evidence.

Do not repeat a terminal hook or ambiguous disposal operation without the positive evidence required by the accepted contract.

SE2b-R1 is closed only when retained ownership is both bounded and observable.

## E. Dispatch recovery and failed handoff

Preserve actual ownership and dispatch lookup across every transfer boundary.

Cover:

- Reservation to armed acquisition.
- Armed acquisition to published execution.
- Caller to registry.
- Execution worker to cleanup ownership.
- Cleanup ownership to quarantine.
- Quarantine to reclaimer.
- Reclaimer back to retained ownership.
- Terminal disposal to terminal retention.

Failed handoff must leave the actual owner accessible through an accountable destination.

Preserve the accepted distinction between confirmed failure and uncertain native acquisition.

Do not fabricate a resource owner when native acquisition is unknown.

Unknown acquisition evidence must remain truthful and fail closed.

Maintain exactly one actual owner for each resource-bearing lease.

Preserve original dispatch identity throughout recovery.

Report eviction must not remove the only recovery route to retained resources.

## F. Reclaimer and recovery semantics

Preserve the accepted reclaimer architecture, bounded scheduling and cleanup attempt accounting.

Requirements:

- Cleaning is published before an actual cleanup attempt.
- One authorized combined attempt counts once.
- Cached observation does not create an attempt.
- Direct terminal disposal does not create an artificial attempt.
- Failed queue delivery preserves actual ownership.
- Reclaimer interruption preserves actual ownership.
- Concurrent recovery cannot acquire the same lease twice.
- Backend hook panic retains the actual lease.
- Persistent failures remain bounded and do not busy-poll.
- Existing fairness and retry budgets remain intact.

Preserve independent process and reader settlement evidence.

Reader-only recovery must not:

- Query stale process or job identities.
- Repeat process termination.
- Replay consumers.
- Restart capture.

Process-only recovery must not issue new reads or invalidate cached reader completion.

Do not retroactively rewrite the returned execution result.

## G. Abandonment, acknowledgement and eviction

Preserve the accepted H1/H2 settlement and abandonment contracts.

Explicit abandonment may release an execution barrier when authorized by the existing policy.

It does not establish successful resource reclamation.

If actual resources remain retained after abandonment:

- Keep their capacity charge.
- Preserve dispatch attribution.
- Expose their retained status.
- Preserve the applicable resource-safety guarantees.
- Do not silently destroy their owner.
- Do not automatically retry unsafe disposal.

Holder acknowledgement and report eviction must remain distinct from resource release.

Verify that an acknowledged or evicted execution report cannot orphan retained resources.

Preserve truthful resources_not_reclaimed evidence.

No automatic abandonment under capacity pressure or shutdown.

## H. Shutdown and destruction

Integrate all resource-bearing ownership classes into shutdown accounting.

Shutdown must:

- Close admission.
- Preserve actual ownership of in-flight resources.
- Perform only authorized bounded recovery.
- Report unresolved and terminal retained resources.
- Distinguish reclaimed resources from explicitly abandoned but retained resources.
- Preserve dispatch attribution for outstanding ownership.
- Avoid duplicate cleanup or terminal disposal.
- Avoid waiting indefinitely for native completion.

A shutdown report must not claim a clean resource baseline while retained native resources remain.

Audit destruction of the registry, executor, reclaimer and terminal-retention storage.

Pending kernel-accessible memory must not be freed merely because the ordinary executor lifetime ends.

Any necessary lifetime extension must remain bounded and accountable under the accepted ownership model.

Do not substitute an unbounded process-lifetime leak for registered retention.

## I. Diagnostic and status integration

Expose sufficient structured information through the existing internal custody interfaces to distinguish:

- Active ownership.
- Unresolved cleanup.
- Quarantine or reclaimer ownership.
- Terminal retained ownership.
- Explicitly abandoned but retained resources.
- Reclaimed resources.
- Unknown acquisition or disposal evidence.

Make capacity consumption and admission refusal diagnosable.

Preserve existing status semantics where possible.

Do not introduce host UI, CLI output, logging formats or Session integration in this milestone.

Diagnostic records must not become independent resource owners.

## J. Preserve accepted component invariants

Do not weaken previously accepted behaviour to simplify custody integration.

Preserve:

- Suspended Windows process acquisition.
- Confirmed Job Object assignment before resume.
- Restricted handle inheritance.
- Verified private named pipes.
- Stable kernel-accessible reader storage.
- Exactly-once read consumption.
- Terminal precedence.
- Absolute execution and cleanup deadlines.
- Independent process and reader settlement.
- Sticky capture failure.
- Original panic payload preservation.
- No stale identity reuse.
- Existing Unix process-group supervision.
- H1/H2 barrier and abandonment semantics.

If a shared custody interface must change, audit every backend and caller affected by that change.

## K. Focused regression coverage

Add independent assertions for the following categories.

### Admission and accounting

- Capacity exhausted by active ownership.
- Capacity exhausted by unresolved ownership.
- Capacity exhausted by terminal retained ownership.
- Capacity exhausted by explicitly abandoned retained resources.
- Concurrent admission at the capacity boundary.
- Duplicate dispatch refusal.
- Refusal before native resource acquisition.
- Reservation rollback with no residual.
- Failed preparation with retained residual.
- Ownership transfer without capacity undercount.
- Successful reclamation releasing capacity exactly once.

### Ownership continuity

- Caller unwind before and after acquisition.
- Setup residual retained through failure.
- Confirmed acquisition before publication.
- Unknown acquisition outcome.
- Failed worker or reclaimer handoff.
- Backend hook panic.
- Secondary cleanup panic.
- Terminal disposal panic.
- Actual pending reader storage retained through transfer.
- Dispatch lookup after each applicable failure.
- No duplicate ownership.

### Abandonment and report lifecycle

- Explicit abandonment releasing only the authorized barrier.
- Abandoned resources retaining their capacity charge.
- Acknowledgement while resources remain retained.
- Report eviction while resources remain retained.
- Terminal retained resources visible after ordinary report eviction.
- No premature capacity release.
- No automatic abandonment.
- No repeated unsafe disposal.

### Recovery and shutdown

- Concurrent recovery attempts.
- Reclaimer interruption.
- Partial process/reader settlement.
- Reader-only recovery.
- Process-only recovery.
- Cached positive settlement evidence.
- Shutdown with active ownership.
- Shutdown with unresolved ownership.
- Shutdown with terminal retained ownership.
- Shutdown with abandoned retained resources.
- Admission racing shutdown.
- Registry destruction with pending native I/O.
- Accurate cumulative cleanup attempts.

Use controlled seams where native reproduction is unreliable.

Distinguish actual native resource evidence from injected state transitions.

## L. Mixed native resource-stability verification

Execute the authoritative warmed mixed resource-stability campaign identified in the context packet.

Use the specified iteration count within the accepted 50–100 iteration range.

Include representative successful, cancelled, timed-out, failed-acquisition, assignment-failure, output-flood, silent-writer and recoverable-cleanup cases.

Include intentionally retained or abandoned cases in a separately accounted cohort.

Measure and report, where applicable:

- Process handle counts.
- Thread counts.
- Process and Job Object survivor witnesses.
- Reader handles.
- Pending reader allocations.
- Registry ownership counts.
- Quarantine and reclaimer ownership.
- Terminal retained ownership.
- Capacity consumption.
- Outstanding dispatch identities.

Use warmed baselines, isolated fixtures and bounded observation windows.

Verify actual survivor identities using the existing native witness infrastructure.

Do not infer absence of leaked resources solely from a stable aggregate handle count.

Do not infer successful reclamation solely from an empty registry report.

Account separately for:

1. Fully reclaimed executions.
2. Temporarily unresolved executions that later settle.
3. Intentionally retained resources.
4. Explicitly abandoned but retained resources.
5. Unexpected resource growth.

Require no unexplained sustained resource growth in the fully reclaimed cohort.

Demonstrate that deliberately retained resources consume the expected budget and eventually produce admission refusal rather than unbounded growth.

Do not classify deliberately retained resources as clean baseline noise.

Preserve raw measurement evidence and reproducible probe sources.

## M. Recoverable checkpoints

### Checkpoint A — Registered ownership and capacity

- Establish the ownership and accounting contract.
- Implement bounded admission across resource-bearing classes.
- Integrate terminal retained ownership and diagnostics.
- Resolve the accounting and visibility portion of SE2b-R1.
- Add focused platform-neutral regressions.

Commit after focused verification.

### Checkpoint B — Windows retention and recovery integration

- Replace unaccounted private Windows retention.
- Integrate caller unwind and failed handoff.
- Preserve combined process/reader recovery.
- Complete abandonment, eviction and shutdown accounting.
- Verify Windows and affected Unix regressions.

Commit after focused verification.

### Checkpoint C — Resource stability and final verification

- Execute mixed native resource-stability campaign.
- Correct concrete defects discovered.
- Complete regression verification.
- Archive measurement evidence and final implementation record.

Commit the final tested implementation.

If interrupted, preserve completed checkpoints and explicitly record remaining work.

Do not represent an incomplete checkpoint as milestone completion.

## N. Final verification

Run:

- Windows focused suite, three default-parallel runs.
- Windows focused suite, one serial run.
- Expanded platform-neutral custody suite.
- AI library default execution.
- SE1 shell regressions.
- Accepted H1/H2 regressions.
- AI all-targets compilation check.
- Formatting and Git diff checks.

Because shared custody changes are expected, run affected Unix supervision and custody regressions on WSL using a native ext4 working tree.

Preserve exact tested revision and platform provenance.

Reuse existing watchdogs, fixtures and build artifacts where safe.

Do not dispatch full CI during implementation. Full cross-platform verification will be handled against the evaluated revision.

## O. Context preparation assessment

Briefly record:

- Baseline match.
- Useful packet sections.
- Material omissions or stale references.
- Additional source inspection required.
- Optional historical references actually consulted.
- Approximate time before first production edit.

Do not reconstruct token statistics.

## Deliverables

Archive a concise implementation record containing:

- Exact baseline and checkpoint SHAs.
- Final tested implementation SHA.
- Ownership and capacity transition table.
- Residual-retention inventory after implementation.
- SE2b-R1 closure evidence.
- Admission and capacity semantics.
- Recovery, abandonment and shutdown behaviour.
- Native and controlled regression evidence.
- Mixed resource-stability measurements.
- Reproducible probe locations.
- Remaining limitations.
- Context-packet assessment.

Commit and push the implementation branch unmerged.

## Scope restrictions

No Windows shell transport.

No collector or mailbox redesign.

No Session, CLI, editor, daemon or gevh integration.

No host enablement.

Host-wide reverse-inheritance protection remains a separate mandatory enablement gate.

No unrelated refactoring or speculative durable crash-recovery architecture.

No new dependencies without concrete justification.

Stop after completing and verifying SE2b.1e.
```

## Follow-up

Got interrupted due to usage—check if your last commands affect anything and then continue.
