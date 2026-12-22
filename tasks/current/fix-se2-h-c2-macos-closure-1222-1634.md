# SE2-H-C2 — macOS descriptor closure corrections

- Agent: Ether.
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

- [ ] C2.1 Bound proof: complete inventory (checked sizing and
  response shape, saturation detection, bounded retry, fail
  closed) AND a mandatory allocation bound — enumeration alone
  is refused. Existing high descriptors above lowered limits
  stay supported. Proof scope and the privileged-cap residual
  stated explicitly.
- [ ] C2.2 Native production-path gaps closed via a test-only
  seam at the mark operation: inventory failure before fork;
  EINTR then success; unexpected marking errno → stage 8,
  SpawnFailed, no exec marker, custody settled. Overlap forced
  with a barrier around acquisition and the inventory-to-fork
  interval.
- [ ] C2.3 Cancellation and deadline rechecked after the
  parent-side preparation and before fork; the window is
  exercised by a native test.
- [ ] C2.4 Dependency launch paths accounted for (crossterm
  `tput` fallback; Linux keyring `unixexec` transport):
  current reachable overlap distinguished from future
  host-integration obligations.
- [ ] Focused native macOS ARM + Intel verification;
  existing inheritance/stdio/handshake/cleanup/gate/high-fd
  coverage retained. No full CI, no merge.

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
