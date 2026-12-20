# SE2b.1 — Windows Supervision Implementation Specification

**Status:** reviewed implementation addendum for the Windows supervision
slices. It records the accepted review decisions; it is not a new
architecture proposal. Where this addendum differs from
`docs/SE2B1-DESIGN-Pi.md`, the reviewed amendments in
`docs/SE2B1-DESIGN-EVALUATION-CODEX.md` and the authoritative
`SE0-FINAL-AMENDED-SPECIFICATION.md` govern.

**Baseline:** `shell-execution` at `07dfa6cf65b281ef5223e79cd3a82c670ed9f6d5`
(accepted SE2b.0 implementation `aa942bac220763c241094c499c28b3982f082285`,
documentation closeout `07dfa6c`).

**Scope:** native Windows process supervision foundation. Shell resolution,
shell transport, Session attachment, collector/mailbox integration and host
enablement remain outside these slices unless a later assignment explicitly
extends them.

## 1. Reviewed decisions

### 1.1 Process creation and durable pre-creation ownership

Every Windows spawn, including direct foundation tests, must have a durable,
caller-accessible custody registry and a reservation before any process is
created. A throwaway local registry that loses its last external handle is
insufficient. The dispatch lookup must remain accessible to the caller even
when a panic prevents returning a custody token.

Before launch, reserve registry capacity and ensure the reclaimer is
available; prepare the deposit, lease, job/pipe resources, attribute storage
and a zeroed process-information output slot. An already-armed guard owns the
API output storage. On a successful `CreateProcessW`, commit the valid
process and thread handles and the post-create status in an infallible,
non-unwinding sequence. No tracing, formatting, allocation, test hook,
fallible conversion, endpoint close or callback may intervene. Once creation
succeeds, no later path may roll back as no-spawn.

On failure, ignore the undefined output parameters completely: failure
outputs are never interpreted as valid resources. Keep guard ownership
continuous across moves, including a failed transfer. Closing a process
handle alone cannot kill an unassigned suspended child.

`CREATE_SUSPENDED` controls only the primary thread. The trust assumption is
that no outside actor starts or injects threads into the child, resumes it,
or tampers with private handles. External termination remains in scope. Host
death between creation and assignment can still strand a suspended process,
even with perfect unwind handling; SE0 A9.4 limits kill-on-close to
assignment and actual last-handle closure. Creation-time job assignment is a
credible later hardening option, but changes the failure boundary; this
review keeps the explicit suspended-create, assign, then resume sequence.

### 1.2 Assignment and resume state separation

Do not use a single `contained: bool` as the cleanup decision. Track
assignment state separately from resume state:

- Assignment state: never attempted, in progress/unknown, confirmed, or
  failed.
- Resume state: not attempted, ambiguous/already entered, or released.

Commit success before any unwind point. `AssignProcessToJobObject` can fail
with termination, and accounting can permit transient charges on a failed
association. On failure or interrupted publication, never resume. Observe
the exact leader, terminate by handle if needed, and settle the private job
too when association was attempted or is uncertain. Keep both until proven.
A zero job count alone misses an unassigned child. Never terminate an ambient
host job. If association was reliably never attempted, no private job members
are possible.

For a confirmed assignment, terminate remaining owned members even after a
natural leader exit. A transient query failure must not suppress termination
through a known valid job handle. Recheck proof after failures, including
access denied on an already exited process. `TerminateProcess` is
asynchronous. A failed query alone does not prove lost identity. Stop using
genuinely lost handles, including stale numeric closes, preserve independent
valid resources, never retarget by PID, and report unknown counts as unknown,
including where a job count omits an unconfirmed leader.

`ResumeThread` has four distinct outcomes:

| Return | Required interpretation |
|---|---|
| `1` | Normal release. Record that the process may have run immediately. |
| `0` | Already unsuspended. Abort and report `Uncertain`, regardless of later exit code. |
| `2..=DWORD_MAX-1` | Successful decrement, still suspended at that instant. Never loop. Unexpected interference defeats a history inference: default to `Uncertain` unless continuous suspension is independently established. |
| `DWORD_MAX` | Call failed; save the error immediately. It says nothing conclusive about current liveness. `SpawnFailed` only with intact proof of never running; otherwise `Uncertain`. |

Enter the ambiguous state before the call so an interrupted success cannot
become a pre-execution failure. Wait failures after release are `Uncertain`
unless a terminal winner is already known. Record leader signaling separately
from successful exit-code retrieval. An exit-code query error cannot undo an
observed signal. Preserve the conservative requirement for a full success
result and distinguish the missing code in diagnostics.

### 1.3 Cancellation and deadline precedence

Start the absolute monotonic deadline before preparation. Check cancellation,
then expiry, before launch, after creation, following assignment, and at the
last pre-resume decision. A failed assignment wins as `SpawnFailed` under the
suspension assumption. Cancellation already observed before attempting
assignment prevents that attempt. An abort outcome survives cleanup failure.
The final pre-resume check is the decision point; a cancellation arriving
between it and the syscall can still allow execution. Shutdown closes
admission, not every in-flight system call.

After successful release, prefer an observed leader exit over cancellation
over deadline expiry, preserve exactly one winner, and never convert cleanup
exit codes into the command outcome. Pre-resume cancellation or timeout means
user code provably never ran; cancellation or timeout noticed after
successful resume never claims non-execution.

### 1.4 Windows cleanup proof

The proof claim is deliberately narrow: **the owned job has no active
members**. Leader exit plus a zero active count does not establish that every
descendant process object has signaled. If the supervisor holds additional
verified member handles, wait for those within budget too; do not silently
claim the stronger interpretation.

Use a fresh private, non-inheritable, unnamed Job Object with
`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and neither breakaway flag, with no
uncontained fallback. Parent UI restrictions, invalid nesting, security or
quotas may prevent creation or assignment. An ancestor allowing breakaway
cannot override a disallowing immediate job. Broker-created processes may
never join the job and are outside owned containment.

Proof requires:

1. the leader process handle observed signaled;
2. a fresh successful `QueryInformationJobObject(...,
   JobObjectBasicAccountingInformation)` reporting `ActiveProcesses == 0`
   after that observation;
3. no outstanding assignment;
4. no outside admission authority;
5. no contradictory evidence;
6. the reader settled and all owned handles closed.

Cache proof per component. A nonzero count with references open can be
conservative. Save the signaled leader's status and release unnecessary
references before requerying if needed, while preserving job ownership.
Neither waiting on the job handle nor completion-port messages replace the
accounting query.

Cleanup uses one unified sequence for supervisor, emergency unwind, reclaimer
and abandonment. For an uncontained suspended process, terminate by handle if
needed, wait boundedly for the process handle to signal, and retrieve the exit
code; failure leaves the lease unresolved. For a job-contained process,
observe leader exit and job accounting, terminate the job when the leader is
running or `ActiveProcesses > 0`, then poll within the settlement bound until
both leader signaled and `ActiveProcesses == 0`; disagreement is unresolved.
A query failure indicating lost handle/ownership is `OwnershipLost`; stop all
operations on that handle and never target PIDs. Transient query failures
retain the lease. Closed handles are not proof and are closed only after
proof. Structured failures are content-free and PID-free, with truthful
`leader_exit_known` and `live_members`.

A confirmed-empty owned job reports `Complete`; broker or explicitly unowned
processes cannot be excluded. Known survivors are never hidden under
`SurvivorsPossible`. Windows has no accepted graceful TERM analogue: V1 uses
immediate job termination and bounded settlement.

### 1.5 Restricted handle inheritance and reverse-inheritance host gates

Two independent inheritance directions must be controlled.

**Our spawn:** use absolute application and cwd paths, a mutable command
line, an explicit Unicode environment block, a correctly sized
`STARTUPINFOEXW` with `STARTF_USESTDHANDLES`, inheritance enabled, and exactly
two distinct inheritable handles: child stdin read and the common
stdout/stderr write. Validate every API return. Keep attribute values and
aligned backing storage stable until deletion, and delete only initialized
attribute lists. Close parent child-end copies on every path and close the
stdin writer before resume. EOF depends on closing every writer, not closing
the parent's stdin read copy. Keep job, event, process, thread and output
server handles non-inheritable.

**Reverse inheritance (host gate):** a restricted handle list constrains only
the particular `CreateProcessW`. Another inheriting spawn in the host can
acquire the output writer, inject output and delay EOF; a supervisor-only
mutex does not protect against it. Before host enablement, either all
launchers must use verified restricted lists/no inheritance, or they must
share a process-wide spawn gate covering from before the first inheritable
handle exists through closing/clearing the last, including errors and panic.
Unrestricted launchers must participate across creation. Bound gate
acquisition and recheck cancellation. Audit std, native libraries, plugins
and existing launches (for example editor Git). Where participation cannot be
guaranteed, withhold enablement or isolate creation in a dedicated process
after separate review. This is a host-enablement prerequisite, not a claim
made by the native supervisor tests.

### 1.6 Named-pipe security and endpoint verification

Use a verified private pipe pair: fresh unpredictable non-secret-derived
names, `FILE_FLAG_FIRST_PIPE_INSTANCE`, local-only `PIPE_REJECT_REMOTE_CLIENTS`,
a single inbound instance, byte and wait modes, an overlapped server and a
synchronous child writer. A child CRT/shell calling `WriteFile` with a NULL
`OVERLAPPED` requires the synchronous writer endpoint. Use an explicit
least-privilege DACL for the intended logon/security context; test restricted
tokens. Reject remote clients. Neither obscurity nor ACLs exclude same-account
interference.

Check server and client handles against `INVALID_HANDLE_VALUE`. Never open a
client after a failed first-instance creation. Keep the sole server open;
require our own successful client open; verify both endpoint process IDs
against the current process before inheritance. On collision, stolen
connection, mismatch or indeterminate pairing, discard safely and fail closed
or retry with a fresh name within a small bound. Never reconnect to a
stranger, wait indefinitely, or retry the actual command.

Prefer the immediate client connection and omit a redundant `ConnectNamedPipe`.
If `ConnectNamedPipe` is retained, give it its own valid stable `OVERLAPPED`
and event. `ERROR_PIPE_CONNECTED` establishes a connection, not peer identity.
`ERROR_IO_PENDING` creates real pre-spawn custody, invalidating unconditional
rollback; it must be settled or retained even on cancellation. Avoiding that
state is materially simpler.

### 1.7 Stable overlapped I/O ownership

Own the reader inside the lease before issuing I/O. Preallocate a stable
operation object (for example pinned non-`Unpin` storage with appropriate
interior mutability and raw FFI pointers) containing a zeroed `OVERLAPPED` and
fixed buffer; own the server handle and dedicated manual-reset event alongside
it. Move only the owning indirection. While I/O is in flight there must be no
outstanding Rust borrow of kernel-mutated memory, no reborrow of the whole
operation to inspect it, and no buffer access, resize, reuse, event reset or
close. Document any unsafe `Send` proof for unique cross-thread ownership.
Callbacks, borrowed sinks and collector references stay outside the
transferable lease.

Set an issuing state before FFI and publish the actual result without an
unwind gap. One operation at a time; reset the event and initialize all
fields only when idle. Capture errors immediately. Apply the same discipline
to connect if used. Completion transitions:

| Observation | Transition |
|---|---|
| `ReadFile` returns true | Synchronous completion; obtain actual count with nonwaiting `GetOverlappedResult`; consume once. |
| False, `ERROR_IO_PENDING` | Wait boundedly on the event while also monitoring the leader; reap with `wait=false`. `IO_INCOMPLETE` remains pending. A failed wait, invalid observation or timeout cannot authorize freeing memory. |
| Successful count zero | A zero-length write can yield this. Reissue subject to fairness and deadlines; never infer EOF. |
| `ERROR_BROKEN_PIPE` on the established byte stream | Clean end after earlier data, provided no prior capture failure or truncating stop. `NO_DATA` alone lacks that proof and is conservatively incomplete unless a documented equivalent is established. |
| Cancel succeeded, `ERROR_NOT_FOUND`, or another cancellation error | Still check the original operation. Reap normal bytes once, expected `ERROR_OPERATION_ABORTED` as intentional stop, or a definitive I/O error as capture failure. Distinguish a failed observation from completed I/O with an error. Unexpected abort is not EOF. |
| Completion still unknown | Retain the entire operation, event and pipe; retry observation/cancellation in custody. Do not issue new reads or close a handle to force progress. |

Do not use a Drop cancellation/wait/leak backstop. Keep an outer owner across
supervisor, consumer, drain, emergency handling and transfer. Publish
idle/completed state before invoking a consumer. Catch consumer panic, disable
that consumer, run the same bounded cleanup with a discarding sink, preserve
the original panic and deposit on interrupted settlement. Drop may deposit
into a prearranged owner or close proven-idle resources only. It may not
cancel, wait, retry, close an unresolved kill-on-close job, or forget pending
memory. Quarantine retains the actual lease. Only after explicit recorded
abandonment, if terminal I/O still cannot be observed, retain the whole
outstanding allocation and required handles for process lifetime, document
the resource cost, and prevent automatic field destruction. Never leak as
routine panic recovery.

### 1.8 Independent process and reader settlement

Process and reader are independent proofs with one publication. A process-only
retry must not reissue reads. A reader-only retry must not reuse closed job
handles, signal anything, or invoke the old consumer. Lost process identity
forbids further use of that identity but cannot justify dropping pending I/O.
Settle safe components independently or quarantine residual ownership.

With zero job members and pending I/O, publish a reader-specific
`CleanupStatus::Failed`, custody token, outstanding barrier and truthful zero
member count. A held external writer whose cancellation has successfully
settled may instead give incomplete capture while permitting complete cleanup.
Freeze the delivered result. Bytes discovered later belong to custody
disposal and are never added retroactively as output.

### 1.9 Bounded observation, cleanup and drain policies

Pin the following policy bounds (reviewed as bounded policy, not a hard
scheduler wall-time guarantee):

| Bound | Value |
|---|---|
| Supervisor poll slice | 10 ms maximum |
| Per-turn read budget | 16 × 8 KiB maximum, including zero-progress completions |
| Termination settlement | 500 ms |
| Final drain | 100 ms / 1 MiB maximum |
| Dedicated cancel/reap | At most 100 ms after drain |

Use absolute cutoffs, clamp inner waits to the remaining outer attempt budget,
and never restart a budget on errors or readiness. The planned post-decision
wait budget is 700 ms before overhead. Never spin on an already signaled
leader during drain. Check time and control during floods, avoid rounding to
infinite waits, and require bounded nonblocking consumers. Measure full
elapsed time; Windows scheduling, launch, API calls and callbacks have no
hard wall-time guarantee.

Keep `capture_failed` sticky after diagnostics are consumed. Limit delivery by
remaining cap and time; account late observed bytes as discarded when delivery
has stopped; preserve the original stop and mark totals as lower bounds when
remaining output is possible. Deadline or cap cannot turn into complete
capture on a later EOF. Preserve the accepted `DrainReport` semantics.

### 1.10 Terminal-retention accounting obligation SE2b-R1

The accepted SE2b.0-C1 custody core retains the actual lease when a terminal
backend hook panics, so resources are never silently destroyed, double
disposed, or allowed to reopen a released barrier. On Windows a retained
lease can own real job/process/reader/event handles and stable pending-I/O
allocations, so terminal retention is a resource obligation, not only a
diagnostic detail.

**SE2b-R1:** Windows terminal retention must be accounted for explicitly and
observably across the supervision and custody slices:

- retained terminal leases must be countable/observable in resource-stability
  accounting and distinguished from deliberately abandoned leases;
- they must never be omitted from baseline handle/thread comparisons or
  reported as reclaimed;
- diagnostics must retain the custody id, terminal operation and original
  panic text;
- tests must include a terminal-hook panic case proving the actual lease is
  retained once, not disposed, not retried and counted as retained, and hosts
  must not claim a clean resource baseline while terminal retention exists;
- the ownership primitives must not add hidden Drop disposal that would
  bypass this accounting.

SE2b.1a records this obligation and keeps its ownership types compatible with
`LeaseOwner`/`CustodyBackend`; the full Windows resource-stability accounting
lands with SE2b.1e.

## 2. Implementation slices

Each slice is independently evaluated and must not implement later slice
scope early.

1. **1a — Ownership foundation.** Approved specification addendum; private
   native handle ownership primitives with API-specific failure-sentinel
   distinction, explicit move-only transfer, exactly-once close for safely
   disposable handles, explicit distinction from settlement-required
   resources, panic-safe acquisition/publication, no hidden Drop cleanup, and
   compatibility with `LeaseOwner`/`CustodyBackend`. Establish durable
   caller-accessible registry reservation and dispatch lookup before process
   creation, the armed process/thread output slot, infallible post-success
   publication and failure-output rejection. Test without calling
   `CreateProcessW`.

2. **1b — Process supervision.** Suspended `CreateProcessW` with explicit
   handle list, inheritance gates, private kill-on-close non-breakaway Job
   Object, separate assignment/resume state, cancellation and deadline
   precedence, resume decision table, unified cleanup and Windows proof
   (leader signaled plus fresh zero `ActiveProcesses` query plus settled
   reader/closed handles), bounded settlement, panic/deposit/quarantine
   handling, and native deterministic tests.

3. **1c — Overlapped reader.** Verified private named-pipe pair and endpoint
   verification, stable pinned overlapped operation owned by the lease,
   completion/cancellation/reap state machine, zero-length read handling,
   `BROKEN_PIPE`/`NO_DATA` accounting, bounded final drain and reader-specific
   failure/quarantine paths.

4. **1d — Combined supervision.** Integrate process supervision and the
   overlapped reader under one supervisor loop; implement exact terminal
   precedence, independent process/reader settlement, pinned bounded
   observation/cleanup/drain policies, neutral drain-accounting sharing where
   needed, and deterministic seams for combined failure, panic and transfer
   transitions.

5. **1e — Custody integration and resource stability.** Connect the real
   Windows process/reader lease through the accepted custody backend and
   registered execution path (reservation, observe/attempt/proof,
   lease transfer, quarantine, abandonment, reclaimer and shutdown), implement
   SE2b-R1 terminal-retention accounting, and prove repeated mixed-path runs
   return handle/thread/owned-resource counts to baseline with no untracked
   readers, workers or survivors. No shell transport or production host
   enablement is added by this slice.
