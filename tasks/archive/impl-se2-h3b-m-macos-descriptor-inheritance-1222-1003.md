# SE2-H3b-M — macOS Descriptor Inheritance Safety (implementation record)

## Report

- **Outcome:** partly done — implementation complete and
  pushed; native macOS verification dispatched and pending
  (by design, per the assignment's stop-polling rule). Not
  claimed accepted.
- **What changed:** macOS forward-inheritance marking sweep in
  `exec_child` with a parent-established enumeration bound;
  shared host launch gate (`ai/src/spawn_gate.rs`) wired into
  the executor, CLI extension `posix_spawn` and CLI
  document/rrg spawn; production-path macOS test suite;
  targeted verification workflow. 8 files (5 modified, 3 new)
  at `c4318f9`.
- **How:** bound = max(highest enumerated fd + 1,
  kern.maxfilesperproc, finite hard RLIMIT_NOFILE), computed in
  the parent inside the gate span after the spawn pipes exist;
  enumeration failure fails the spawn closed pre-fork. Child
  marks `[3, bound)` CLOEXEC via `fcntl`, preserving 0/1/2 and
  the handshake writer; EBADF skipped, EINTR retried, other
  errors fail closed as `STAGE_CLOSE_FDS`. Gate spans cover
  spawn only — never waits, draining or cleanup; RAII release;
  poison recovered. Document/rrg moved from `Command::output()`
  to gated `spawn()` + `wait_with_output()`. Linux closure
  untouched.
- **Verification:** local Linux — gev-ai lib 456/456 exit 0,
  gev-cli 166 passed with 2 environment-caused failures
  (update staging tests vs the sandbox's 512 MB /tmp tmpfs;
  both pass with TMPDIR on real disk, 2/2 exit 0); new unit
  tests 6/6; `spawn_gate.rs` type-checked for
  aarch64-apple-darwin. Native: run `50951973676` at `c4318f9`
  (macos-15 + macos-15-intel) — **pending**.
- **Left over:** the native results; the marking-failure
  branch's lack of a Darwin fault injector (recorded in the
  Verification section); the five deferred/residual items in
  their own section below, none claimed resolved.

## Record

- Agent: Ether.
- Started: 2026-12-22 10:03 +0800. Completed (implementation
  and local verification): 2026-12-22 10:22 +0800.
  Starting revision verified:
  `1bc90ba6f84169a530894f0b45d99f7abe60c584` — local HEAD,
  `origin/feat/se2-host-safety` and worktree state all
  confirmed equal/clean before the first edit.
- Implementation commit: `c4318f9` (same branch).
- Scope: macOS implementation only. The accepted Linux
  `close_range` closure is byte-untouched in behaviour (the only
  shared edit is the `exec_child` signature, which gains the
  bound parameter Linux ignores). No Windows changes, no
  lifecycle/custody changes, no new dependencies, no full CI,
  no merge.

## Changed files

- `ai/src/spawn_gate.rs` (new) — the shared host launch gate.
- `ai/src/lib.rs` — registers `pub mod spawn_gate` (unix only).
- `ai/src/exec/unix.rs` — executor gate span (replaces the
  executor-private `SPAWN_SERIAL` with the shared gate, same
  span), parent-side macOS closure bound, child marking sweep,
  module documentation.
- `ai/src/exec/unix/tests.rs` — `combine_close_bound` unit tests.
- `ai/tests/se2h3b_macos.rs` (new) — production-path macOS suite.
- `cli/src/extensions.rs` — gate around the `posix_spawn` call
  (macOS only).
- `cli/src/document.rs` — rrg launch restructured from
  `Command::output()` to gated `spawn()` + `wait_with_output()`
  outside the gate (non-Windows path; behaviour preserved).
- `.github/workflows/h3b-macos-verify.yml` (new) — targeted
  macOS verification (see Verification).

## H3b-M.1 — Forward inheritance (marking sweep)

Child (`exec_child`, macOS cfg, after `chdir`, immediately
before `execve` — the same position as the Linux closure):
`sweep_unrelated_descriptors(bound, error_write)` marks every
descriptor in `[3, bound)` with `fcntl(F_SETFD, FD_CLOEXEC)`,
skipping the handshake writer (already CLOEXEC; it must survive
until `execve`, whose EOF remains the parent's success signal).
`EBADF` is skipped (absent descriptor in a sparse table),
`EINTR` retries the same descriptor, any other error reports
through the handshake as `STAGE_CLOSE_FDS` (stage 8, added by
H3b-L and already in the parent's valid-stage set) and the
child exits without executing. `fcntl` only: async-signal-safe,
no allocation, no enumeration in the child. All other child
ordering (setsid, signal reset, dup2s, chdir) is unchanged.

Parent bound (`macos_close_bound`, inside the launch-gate span,
after `SpawnPipes::new()` so the executor's own pipes are part
of the inventory, before `fork`): enumerate own descriptors via
`proc_pidinfo(PROC_PIDLISTFDS)` — enumeration failure fails the
spawn closed with `SpawnFailed` before any fork — then
`combine_close_bound` takes the maximum of:

- highest enumerated fd + 1 (mandatory component),
- `kern.maxfilesperproc` via `sysctlbyname` (when readable),
- hard `RLIMIT_NOFILE` (when finite),

rejecting overflow and out-of-range results (`None` → fail
closed). This is exactly the bound H3a-M validated: the maximum
form is what covers a descriptor opened above a subsequently
lowered soft or hard limit (it survives, enumeration sees it,
and the lowered limit cannot drag the bound down).

Allocation-window reasoning (also in the code): between
enumeration and fork the executor allocates nothing further;
gated participants cannot create descriptors (the gate is held
across the span); a descriptor another thread nevertheless
creates receives the lowest free number — at most `highest + 1`
per allocation and in practice far below the sysctl component.
The privileged-sysctl-lowering residual is recorded under
Limitations.

## H3b-M.2 — Shared launch gate

`gev_ai::spawn_gate::acquire()` returns an RAII
`MutexGuard<'static, ()>` over one process-wide mutex.
Poisoning is recovered via `into_inner` — the mutex protects no
data, so a poisoned lock carries no inconsistent state, and a
participant that panics while holding the gate cannot wedge
later launches. Participants and spans:

- **Executor** (`exec/unix.rs`): the pre-existing span,
  unchanged — acquired before `SpawnPipes::new()`, explicitly
  dropped after the parent closes the child's pipe ends
  post-fork. Never held across supervision, waits or draining.
  (On Linux/Android the executor does not take the gate: atomic
  CLOEXEC creation makes it unnecessary, as before.)
- **Extensions** (`cli/src/extensions.rs`): guard acquired
  immediately before the `posix_spawn` call and dropped when
  `spawn()` returns; the wait lives in `UnixChild::wait`,
  outside the gate. macOS cfg only.
- **Document/rrg** (`cli/src/document.rs`): `Command::output()`
  replaced by `spawn()` under the gate followed by
  `wait_with_output()` after release — `output()` would have
  held any gate across the child's whole execution and drain.
  Executable, arguments, stdin (null), captured stdout/stderr
  and the caller's error classification are unchanged (a spawn
  error and a wait error both surface as the same `io::Error`
  return as before).

No participant calls another while holding the gate (the
executor's span is internal; the two CLI spans wrap single
syscalls), so there is no nesting or lock-order surface.

## H3b-M.3 — Verification

Local (this Linux VM): `cargo check` clean for gev-ai and
gev-cli (host target); `spawn_gate.rs` additionally type-checked
standalone for `aarch64-apple-darwin` including its tests (the
full crate cannot be cross-checked here — the `ring` build
script needs a Darwin C toolchain); the macOS test file parses
and compiles as an empty crate under its cfg. Unit tests on
Linux: `combine_close_bound` 4/4, `spawn_gate` 2/2 (acquire/
release, poison recovery). Full gev-ai lib suite on Linux:
**456 passed, 0 failed, exit 0** (the pre-existing 450 plus the
6 new unit tests). Full gev-cli suite on Linux: 166 passed,
2 failed, 2 ignored in the main suite (plus 3 single-test
suites green). The 2 failures are both `update::tests`
component-update staging tests failing with "No space left on
device (os error 28)": they stage release archives under
`std::env::temp_dir()`, which in this sandbox is a 512 MB
tmpfs at /tmp, while the real disk had 221 GB free. They touch
no code this milestone changed. Re-run of exactly those two
tests with `TMPDIR` pointed at real disk: **2 passed, exit 0**
(~295 s — they are simply slow). Recorded as an environment
property of this VM, not a regression and not a pass claimed
for the default configuration.

Native (both architectures): targeted workflow
`h3b-macos-verify.yml` (matrix macos-15 + macos-15-intel,
45-minute timeout) at the exact implementation revision
`c4318f9`: **run ID `50951973676`**, status queued when
recorded. Steps: gev-ai lib tests; `se2h3b_macos`
(`--test-threads=1`, covers brief items 1–8 and the overhead
measurement); the SE2a.1/2a.2/2a.3/H2 Unix regression suites
(item 10); the full gev-cli suite (item 9). **Native results
are pending** — this record does not claim them. Per the
assignment, polling stops here; the results belong to the
review.

Coverage note for item 4: bound-acquisition failure is covered
by the `combine_close_bound` unit tests (missing enumeration →
no bound → parent fails closed pre-fork, by code path). A
child *marking* failure (an `fcntl` error other than
EBADF/EINTR) has no syscall-level fault injector on Darwin —
there is no seccomp equivalent available to the fixtures — so
that branch is covered by its shared `write_child_error` code
path (natively exercised by the Linux failure tests) and by
the H3a-M broken-sweep fixture, which proved the stage-8
record shape against the production stage constant. This is a
coverage limitation, stated rather than papered over.

## Deferred scope and residual limitations (explicit)

1. Privileged lowering of `kern.maxfilesperproc` remains
   untested (needs an isolated disposable environment with
   explicit authorization). A descriptor inherited from a
   parent started under a higher value, after a privileged
   lowering, could sit above every bound component; this is
   the one known escape from the bound, recorded in H3a-M and
   in the `combine_close_bound` documentation.
2. Parent enumeration is not an atomic fork-time inventory;
   the allocation-bound reasoning in the H3b-M.1 section above
   is the documented cover for the enumeration→fork window.
3. General extension forward inheritance (an extension child
   receiving host descriptors via NULL-attributes `posix_spawn`)
   remains a separate hardening task, as classified in H3a-R1;
   H3a-M verified the designated mechanism
   (`POSIX_SPAWN_CLOEXEC_DEFAULT`) works, but wiring it into
   extension dispatch was out of this assignment's scope.
4. Daemon startup, the macOS `ps` process check and editor Git
   launches do not participate in the gate yet; they must
   participate before their hosts' enablement checkpoints
   (also listed in `spawn_gate.rs`).
5. Intel sweep latency is measurable (H3a-M: 26.7 ms at bound
   46080, vs 2.0 ms at bound 10240 on ARM) and remains a
   potential performance optimization target; it is a
   per-execution cost paid only on macOS.

## Requirements checklist

- [x] Exact HEAD, remote revision and clean worktree verified
  at `1bc90ba`.
- [x] M.1 sweep in `exec_child`; parent-established
  enumeration-based bound; fail-closed on bound or marking
  failure via `STAGE_CLOSE_FDS`; Linux closure untouched.
- [x] M.2 gate implemented and wired for executor, extensions
  and document/rrg with the specified spans; RAII release;
  poison-tolerant; never held across waits/draining/cleanup.
- [ ] M.3 native verification — run `50951973676` dispatched
  at `c4318f9`; results pending at record time. (Local Linux
  verification is complete, per the Verification section.)
- [x] Deferred scope and residuals recorded above, none
  claimed resolved.
- [x] Boundaries respected: no Linux production change, no
  Windows change, no lifecycle/custody change, no extension
  forward-inheritance hardening, no H4, no new dependencies,
  no full CI, no merge.

## Original prompt (SE2-H3b-M, 2026-12-22)

# SE2-H3b-M — macOS Descriptor Inheritance Safety

Agent: Ether

Use a fresh session.

Repository: gev

Branch: `feat/se2-host-safety`

Required starting revision: full committed SHA corresponding to `1bc90ba`.

Verify exact HEAD, remote revision and clean worktree.

H3b-L and H3a-M research are accepted at the checkpoint level.

This assignment authorizes macOS implementation only.

## Required context

Read:

- Repository workflow instructions and MAP.md.
- Accepted revised SE2-H implementation plan.
- H3a report and R1 correction.
- H3a-M final research report and native probe results.
- H3b-L implementation and archived task record.
- Existing Unix executor and affected CLI launch paths.

## H3b-M.1 — Forward descriptor inheritance

Implement the accepted macOS CLOEXEC marking sweep inside the existing exec_child path.

Use the enumeration-based combined closure bound established during H3a-M.

Calculate and validate the bound in the parent before fork.

Account for:

- Existing high-numbered descriptors.
- Lowered soft and hard limits.
- Descriptors allocated between enumeration and fork.
- Enumeration completeness, buffer sizing and failure.
- Integer overflow and invalid bounds.

Fail closed if a defensible bound cannot be established.

Inside the child:

- Preserve standard descriptors 0, 1 and 2.
- Preserve the exec-error handshake writer until successful exec.
- Mark unrelated descriptors CLOEXEC.
- Treat EBADF as an absent descriptor.
- Handle EINTR without silently skipping a descriptor.
- Report unexpected failures through STAGE_CLOSE_FDS.

Preserve async-signal safety. No child-side allocation or descriptor enumeration.

Preserve existing setup ordering, handshake semantics, process group handling, cancellation and cleanup.

Do not change the accepted Linux close_range implementation.

## H3b-M.2 — Shared launch gate

Implement the small shared macOS launch gate specified in H3a-R1.

Wire the following participants:

- Unix executor descriptor acquisition and fork.
- CLI extension posix_spawn.
- CLI document/rrg subprocess creation.

For the executor, preserve the accepted acquisition span through parent-side closure of child pipe ends.

For extensions, cover the posix_spawn call.

For document/rrg, replace the gated Command::output pattern with spawn under the gate followed by wait_with_output outside it.

Preserve existing executable selection, arguments, environment, cwd, stdio, output capture and error classification.

The gate must:

- Release through RAII.
- Tolerate poisoning according to the accepted design.
- Never be held across child execution waits, output draining or cleanup.
- Avoid nested acquisition and lock-order regressions.

Do not implement a generic Unix launcher framework.

## H3b-M.3 — Native regression verification

Run targeted verification on both supported macOS architectures.

Verify through actual production paths:

1. Unrelated file and socket descriptors do not survive shell exec.
2. Standard descriptors and handshake behavior remain correct.
3. High-numbered descriptors above lowered soft and hard limits are excluded.
4. Bound acquisition and marking failures fail closed without executing the command.
5. Concurrent executor and unrelated host subprocess creation does not leak executor descriptors.
6. Unsafe positive controls detect reverse inheritance and delayed EOF.
7. Gate release works on success, failure and panic paths.
8. The gate is not held during child waits or output draining.
9. Existing extension and rrg behavior remains unchanged.
10. Accepted Unix executor lifecycle and cleanup regressions pass.

Measure production sweep overhead and record actual bounds and syscall counts.

Reuse existing native research fixtures where appropriate.

## Deferred scope and residual limitations

Record explicitly:

- Privileged lowering of kern.maxfilesperproc remains untested.
- Parent enumeration is not an atomic fork-time descriptor inventory; document the allocation-bound reasoning that covers intervening descriptor creation.
- General extension forward inheritance remains a separate hardening task.
- Daemon startup, macOS ps and editor Git must participate in the gate before their relevant host-enablement checkpoints.
- Intel sweep latency is measurable and remains a potential performance optimization target.

Do not claim these limitations have been independently resolved.

## Boundaries

- No Linux production changes.
- No Windows changes.
- No generic launcher redesign.
- No executor lifecycle or custody redesign.
- No extension forward-inheritance hardening.
- No H4 implementation.
- No new dependencies.
- No full CI or packaging matrix.
- No merge.

## Workflow

Use focused macOS CI jobs covering ARM and Intel.

If remote verification remains pending, record the exact tested revision and run IDs, then stop polling.

Do not claim acceptance while required native results remain pending.

Archive the task record, commit and push.

Report exact revisions, changed files, closure-bound reasoning, gate acquisition spans, native results, measured overhead, remaining limitations and elapsed time.

Stop awaiting review. Do not begin H4.
