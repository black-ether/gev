# SE2-H-C2 — macOS descriptor closure corrections

## Report

- **Outcome:** partly done — all four corrections implemented
  and pushed on the corrective branch; focused native
  verification dispatched and pending.
- **What changed:** `ai/src/exec/unix.rs` (bound combination,
  inventory, a cancel/deadline recheck, a test-only seam),
  `ai/src/exec/unix/tests.rs` (bound unit tests),
  `ai/tests/se2h3b_macos.rs` (five new native tests, header
  updated), the H3b verification workflow (branch trigger).
  No Windows, Linux-behaviour, daemon or editor changes.
- **How:** the sweep bound now requires a complete inventory
  (checked `proc_pidinfo` sizing/shape, saturation retry with
  a doubling floor, fail closed) **and** a mandatory
  allocation component (`kern.maxfilesperproc` or a finite
  hard `RLIMIT_NOFILE`); enumeration alone refuses before
  fork — the E1 `(300, None, None) → 301` counterexample now
  returns `None`. Cancellation and deadline are rechecked
  after that preparation, before fork. A macOS-only test seam
  (`exec::unix::test_hooks`, inert unless armed) drives the
  production child's EINTR retry and stage-8 failure, the
  parent's inventory failure, and a blocked preparation for
  the cancellation window; a barrier test races descriptor
  churn against the inventory-to-fork interval.
- **Verification:** local Linux — gev-ai lib 456/456, exit 0
  (bound unit tests included); the macOS-only production code
  (hooks, mark seam, sweep, inventory) type-checked standalone
  for `aarch64-apple-darwin` against a libc shim, no errors.
  Native: run **51012611206** at `ebf2b7c`, queued on both
  macOS runners when recorded; results pending, polling stops
  here. The full macOS test file cannot be compiled on this
  Linux VM, so its first compile is the native run's.
- **Left over:** the native results. Remaining stated
  assumption (not a claim beyond it): the bound's proof holds
  while the allocation caps in force at fork do not exceed
  the values read during preparation — no unprivileged actor
  can raise either cap; a privileged actor raising
  `kern.maxfilesperproc` inside the interval is outside the
  guarantee, and privileged lowering remains natively
  untested on shared runners. Dependency boundaries are
  accounted in the C2.4 section; the future obligations named
  there stand.

- Agent: Ether.
- Completed: 2026-12-22 16:37:54 +0800.
- Started: 2026-12-22 16:34:37 +0800 (assignment received 16:12;
  readiness was blocked until 16:33 on the missing E1 record —
  it existed only on Jojo's local `feat/se2-host-safety` at
  `be738cc`, unpushed; pushed and read before implementation).
- Branch: `fix/se2-h-c2-macos-closure`, created from the
  evaluated revision
  `26089ccb3db14163f8f28b48e19b93de55514800`.
- Basis: SE2-H-E1 independent evaluation (Codex, verdict
  Not-yet, `tasks/archive/eval-se2-h-e1-host-safety-1222-1429.md`
  at `be738cc`), findings 3, 6 and 7; Pi's accepted SE2-H
  implementation plan (Plan 307–341 for the bound).

## Requirements checklist

- [x] C2.1 Bound proof: complete inventory (checked sizing and
  response shape, saturation detection, bounded retry, fail
  closed) AND a mandatory allocation bound — enumeration alone
  is refused. Existing high descriptors above lowered limits
  stay supported. Proof scope and the privileged-cap residual
  stated explicitly.
- [x] C2.2 Native production-path gaps closed via a test-only
  seam at the mark operation: inventory failure before fork;
  EINTR then success; unexpected marking errno → stage 8,
  SpawnFailed, no exec marker, custody settled. Overlap forced
  with a barrier around acquisition and the inventory-to-fork
  interval. (Implemented; native exercise pending the run
  below.)
- [x] C2.3 Cancellation and deadline rechecked after the
  parent-side preparation and before fork; the window is
  exercised by a native test.
- [x] C2.4 Dependency launch paths accounted for (below).
- [ ] Focused native macOS ARM + Intel verification;
  existing inheritance/stdio/handshake/cleanup/gate/high-fd
  coverage retained. No full CI, no merge.

## C2.4 — Dependency launch-path accounting (E1 finding 7)

**crossterm `tput` fallback (macOS and Linux).** Reachable
today from CLI credential setup
(`cli/src/ask.rs` → `prepare.rs` → `setup.rs` → `prompt.rs`)
and the model picker: on a failed terminal-size query,
crossterm 0.29 spawns `tput` via `Command::output`, outside
the launch gate. **Current reachable overlap with an executor
launch window: none.** Setup runs in the CLI process before
any dispatch; shell execution runs under the daemon/Session
host — a different process with its own descriptor table —
and within the CLI process, setup precedes any in-process
execution in time. **Future host-integration obligation:**
before any integration that (a) places credential or approval
prompts (Plan D9) in a process hosting a live executor, or
(b) attaches an embedded route so setup and execution share a
process and can interleave, the `tput` fallback must join the
launch gate or be proven unable to overlap a launch window.
Until then it is a recorded non-participant, in the class the
`spawn_gate` documentation already names.

**Linux keyring `unixexec` transport.** gevcard's Linux
keyring selection can reach Secret Service over zbus; a
session address selecting `unixexec` spawns a transport child
outside the gate. **Current reachable overlap with the
executor's closure guarantee: none that can break it.** The
Linux executor creates its pipes atomically (`pipe2`
`O_CLOEXEC`) and closes in the child by `close_range`, which
is bound-independent and closes inherited transport
descriptors whenever they were created; no inventory and no
gate participate on Linux. The transport child is a
credential-path spawn outside executor custody; its host
boundary belongs to the gevcard/credential host's own review,
not to H3. **Future obligation:** if a Linux mechanism ever
replaces `close_range` with a bounded sweep, the keyring
transport becomes a launch-window participant and must be
re-audited at that point.

## Original prompt (SE2-H-C2, 2026-12-22)

# SE2-H-C2 — macOS descriptor closure corrections

Follow Flowork.md.

Base: `26089ccb3db14163f8f28b48e19b93de55514800`

Read the SE2-H-E1 independent evaluation, especially findings 3, 6 and 7, and the authoritative host-safety plan.

Create a separate corrective branch from the evaluated revision.

## Required corrections

1. Correct the macOS sweep-bound proof and implementation.

Require both a defensible descriptor inventory and a reliable bound on allocations occurring between inventory and fork.

Do not accept enumeration alone when allocation bounds are unavailable.

Account for response shape, checked buffer sizing, potentially partial or saturated proc_pidinfo results and exclusive sweep endpoints.

Use bounded retry or fail-closed refusal where completeness or allocation bounds cannot be established.

Preserve support for existing high descriptors above subsequently lowered allocation limits.

2. Close the native production-path verification gaps.

Exercise inventory failure before fork, EINTR followed by successful marking, and unexpected marking failure resulting in stage 8, SpawnFailed, no command marker and correct custody settlement.

Force overlap around descriptor acquisition and the inventory-to-fork interval rather than relying on steady-state timing.

3. Recheck cancellation and deadline after the new parent-side preparation work and before fork. Verify this window.

4. Account for the dependency launch paths identified in E1.

Establish the required host boundaries for crossterm's tput fallback and Linux keyring unixexec transport. Distinguish current reachable overlap from future host-integration obligations.

## Verification

Use focused native macOS ARM and Intel verification.

Retain existing descriptor inheritance, stdio, handshake, cleanup, gate-discipline and high-descriptor regression coverage.

Explicitly report any remaining assumptions concerning privileged system-limit lowering. Do not claim a proof beyond the established conditions.

## Boundaries

No Windows changes, generic launcher framework, daemon/editor host integration, new dependencies, full cross-platform CI, SE3 or merge.

If the accepted sweep mechanism cannot establish the required guarantee, stop and report the remaining architectural decision rather than silently weakening it.

Target active time: 20–25 minutes, excluding remote execution.

Commit, push the corrective branch and report exact revisions and native run IDs. Stop polling if remote verification remains pending.
