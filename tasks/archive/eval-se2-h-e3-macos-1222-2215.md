# SE2-H-E3 — Final focused independent acceptance of macOS host safety

Agent: Hana. 2026-12-22 (CST). Evaluation only: no production
changes, no CI dispatch, no packaging, merge or host enablement.

## Accept

**Evaluated C3 implementation
`8142087fc6ae1f0d49934717471c47d69aab8950`** on
`feat/se2-host-safety`, starting from
`8ae10767fae4338f604475c378a01f87f25b437b` (contains the H-E2
evaluation). Scope strictly H-E2 findings 3 and 6 plus C3
interactions; the other five findings and owner policy decisions
were not reopened. Branch tip at review was `327dc58`, one
record-only commit past the implementation (C3 record moved to
archive); no production or test code separates them.

Native verification: run 51076086515, head SHA verified exactly
`8142087…`. Both `verify (macos-15)` and `verify (macos-15-intel)`
completed success, including the relevant steps: production check
without test hooks, gev-ai unit tests, SE2-H3b-M production-path
tests, Unix executor regression suites, concurrent daemon starts,
and gev-cli extension/document tests. Native results are CI
evidence at the exact revision, not rerun here.

## Finding 3 — sweep bound: closed

The pre-fork inventory/limit proof is gone. The parent measures the
forked child's allocated descriptor table via
`proc_pidinfo(PROC_PIDTBSDINFO)` and sends the exclusive bound over
a dedicated CLOEXEC pipe; the child blocks in `receive` before
`sweep` and cannot reach `execve` without a valid bound
(`ai/src/exec/unix/darwin.rs`, `exec_child` ordering in
`ai/src/exec/unix.rs`).

- Mechanism vs XNU: spot-checked `xnu-11417.140.69`
  `bsd/kern/proc_info.c` — `pbi_nfiles = p->p_fd.fd_nfiles`,
  allocated slots, not open count. Per the referenced `fdt_fork`,
  every copied descriptor lies inside that table; a pending
  allocation is copied within it or absent; later parent activity
  cannot enter it. The E2 counterexample (fd 200 settled, limits
  lowered to 64, system cap unavailable) is covered: 200 is inside
  the child's table regardless of limits, and the native
  `final_window_duplication_above_lowered_hard_limit` fixture
  forces exactly that schedule (non-CLOEXEC dup2 to 200 after pipe
  preparation, both limits lowered to 64, held through fork,
  ungated positive control sees it open, gated shell sees it
  closed) on both architectures.
- Fail-closed paths: query failure/short response/wrong PID/
  unrepresentable or out-of-budget bound → no grant, writer closes,
  child read returns EOF/short → stage-8 `SpawnFailed`, no exec.
  Early child exit cannot SIGPIPE the parent (reader held through
  the single four-byte write). Malformed transfer is bounded by
  exact-length read plus child-side range/coverage validation
  (bound must cover bound-pipe and handshake fds, ≤ 65,536).
  Cancellation/expiry observed during the query withholds the
  grant; the writer is retained until settlement so the supervisor
  sees the stop, not a manufactured handshake error; cancellation
  precedence over expiry preserved pre- and post-fork.
- Ceiling and retries: 65,536-slot cap refuses larger tables whole,
  never truncates; sweep is at most 65,533 positions, EINTR retried
  per slot with a finite budget of eight, then stage-8 failure;
  EBADF skipped; handshake writer exempt and already CLOEXEC.
- Ownership/gate: bound pipe created via `make_pipe` (lifted above
  stdio, CLOEXEC) under the shared launch gate; gate held through
  fork, parent child-end closure, query and grant write — one
  fixed-size query and one atomic write, no wait on the child —
  then released before supervision/wait. Parent ends close on every
  path (consumed `BoundPipe`; withheld writer dropped after
  settlement). Child closes both bound ends before exec; stdin EOF
  and the eight-byte handshake are untouched.

## Finding 6 — native evidence and overlap: closed

Deterministic fixtures at production boundaries, all passing on
both architectures in the run above: gate contention observed at
real pipe creation before first CLOEXEC mark with ungated positive
control, competitor released before wait; short query, exact-fd
EINTR retry, EIO stage-8 without exec; prepared cancellation,
expiry and precedence with fork counter proving no fork; stop
during query withholding exec; registered one-slot-registry cases
proving rollback without report pre-fork and `Reclaimed` with known
leader exit, zero live members, capacity reuse and `Drained`
shutdown post-fork. Fault controls now require the `test-support`
feature (`darwin::test_hooks`, `spawn_gate::contended`), and CI
checks production compilation without them.

Lifecycle preservation: C3 diff touches only the Darwin bound
mechanism, its tests, the workflow, and a test-support gate probe.
Custody reservation/disarm, handshake classification, session/
signal/stdio/cwd setup, cleanup and settlement paths are unchanged;
Unix regression suites passed natively. Windows/Linux mechanisms
untouched.

## Non-blocking observations (limitations, not defects)

- The proof depends on XNU `fd_nfiles` allocated-slot semantics;
  a future XNU change to that meaning would invalidate it. The
  dependency is documented in `darwin.rs`. Future compatibility
  concern, not a present defect.
- Tables above 65,536 slots and hosts unable to spare two transient
  pipe descriptors now refuse execution. Deliberate fail-closed
  availability trade, recorded in the C3 record.
- The child's single bound `read` treats EINTR as failure
  (stage-8, no exec): fail-closed and safe, but a signal in that
  window can spuriously refuse a command. Availability nit only.
- Test-support hooks remain process-global atomics; isolation rests
  on the feature gate plus the production compile check, which CI
  now enforces.

Hosts stay disabled; SE3 obligations from H-E2 are unchanged.
