# SE2b.1c-E1 — Independent Windows Overlapped Reader Evaluation

Evaluator: Hana, 2026-12-20 (CST). Branch
`feat/se2b1c-windows-overlapped-reader`; baseline `70135c8`
(contains accepted 1b `de517d7`, ancestry verified), checkpoint A
`f300f0b`, final `916962bcd6798156ed6a6a31af0bbbb5733cc215`,
closeout `d5f382a` documentation-only. Production reader read in
full (860 lines); 27 reader + 65 supervision tests present.

## Verdict: ACCEPT

Ready for consolidation and SE2b.1d (Jo's call). No concrete
blocker found. Native results implementation-reported (no
Windows host here); neutral custody 20/20 independently rerun.

## A Pipe/security
128-bit BCryptGenRandom system-RNG name; FILE_FLAG_FIRST_PIPE_INSTANCE,
single instance, inbound byte mode, PIPE_REJECT_REMOTE_CLIENTS,
overlapped server / synchronous writer; DACL = logon SID only
(effective token, fail-closed on missing/oversize), writer access
FILE_WRITE_DATA|FILE_READ_ATTRIBUTES|SYNCHRONIZE (no GENERIC_WRITE/
CREATE_PIPE_INSTANCE); noninheritable server/event/writer;
endpoint PIDs verified both directions before ready/take_writer;
server failure => no client attempt; single fail-closed attempt
(collision = SpawnFailed-style failure, no foreign connection;
bounded-recovery retry deferred is acceptable private-slice
behaviour, note for 1d). Remote rejection is construction
evidence (REJECT_REMOTE flag), not independently demonstrated.

## B Kernel storage
Pin<Box<KernelStorage>> allocated in lease construction before
any issuance; UnsafeCell OVERLAPPED+buffer, PhantomPinned, cached
raw pointers, Send-only (no Sync); issuing marker set before
ReadFile, outcome published immediately with no fallible work
between; exactly one outstanding op (phase machine); Issuing
never retired/reused/closed; dispose only from Idle. Unsafe
assumptions sound on review.

## C Completion semantics
Sync success/PENDING/INCOMPLETE -> observe via GetOverlappedResult;
only positive terminal evidence (Ok, BROKEN_PIPE, NO_DATA,
ABORTED, PIPE_NOT_CONNECTED) retires; other query errors fail
capture but retain operation. Retire-before-consume, exactly-once;
zero-byte Ok spends credit, never EOF; NO_DATA not EOF; sticky
capture_failed, later EOF cannot erase (stop preserved ReadError);
drain cap/truncation counted discarded_observed.

## D Cancellation
CancelIoEx exact operation; Requested/NotFound/Failed recorded,
none treated as completion, phase unchanged; unexpected abort =
capture failure; late data discarded-counted after first stop,
delivery frozen; withheld completion retains lease+storage;
consumer never replayed (retire precedes callback).

## E Ownership/deposit
Caller-installed lease borrowed through boundaries; prepare
failure disposes partial endpoints from Idle; protected() catches
panic, bounded cancel_and_reap, secondary panic stored, original
payload resumed. Emergency deposit: actual Box<Reader> linked
into pre-existing static Mutex list on lease Drop with live
ends/non-Idle — allocation-free transfer, no unwind point after
take, static never destroyed so kernel storage cannot be freed,
recover_deposit pops exactly one, re-drop re-deposits without
loss/duplication. Unbounded private retention is the documented
1e obligation, not a concealed defect: resources remain actual
and recoverable. No Drop cancel/wait/close, no forget, no
automatic abandonment, interrupted close evidence preserved.

## F Bounds
10ms poll slice (SUPERVISOR_POLL_SLICE), 16x8192/turn, control
checked per read, 100ms/1MiB drain, 100ms reap, absolute outer
deadlines via min(), signalled-event pacing prevents busy-poll.

## G Evidence
92=65+27 tests in source; reported 92/92 x3+serial, custody
20/20 (independently confirmed), lib 494/494, SE1 44/44 are
implementation-reported. Injected completions/faults are
state-machine evidence, distinguished from native observation;
zero-byte/cancel-race/withheld/uncertain-issuance native gaps
are acceptable given conservative phase handling — no further
campaign requested.

## H Dependencies/scope
windows-sys pinned =0.61.2 unchanged; +IO (CancelIoEx/
GetOverlappedResult) +Cryptography (BCryptGenRandom), justified.
No combined supervision/custody/host integration premature.

## I Deferred
1d: joint process+reader ownership before issuance, bounded
combined observation, terminal precedence/deadlines, frozen
delivery, Failed+barrier on unresolved reader even at zero job
members, no old identity/consumer in reader-only recovery.
1e: registered accountable retention replacing private deposit,
backpressure, SE2b-R1, dispatch/shutdown accounting, mixed
stability. Reverse-inheritance mandatory before enablement.

No production changes/merge/CI by evaluator. Deliverable kept
outside repo; archive placement is Jo's.
