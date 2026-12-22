# SE2-H-C3 — macOS descriptor exclusion

## Done locally · native verification pending

[Implementation `8142087fc6ae1f0d49934717471c47d69aab8950`](https://github.com/black-ether/gev/commit/8142087fc6ae1f0d49934717471c47d69aab8950) addresses H-E2 findings 3 and 6 on `feat/se2-host-safety`. The parent now measures the forked child's allocated descriptor table and the child fails closed without a valid bound. Fault controls require `test-support`.

Both Darwin targets passed scoped production and test compilation. Two validator checks and 18 Linux model cases passed, including real gate contention, late duplication, deadline and cancellation precedence before and after fork, and registered settlement.

The implementation push triggered [focused run 51076086515](https://github.com/black-ether/gev/actions/runs/51076086515) for `macos-15` and `macos-15-intel`. I retrieved the run ID by implementation SHA and stopped there. Native production checks, unit, H3b, Unix regression and CLI suites remain unverified. Acceptance and host enablement remain separate. Hosts stay disabled.

The proof relies on XNU reporting allocated slots and the controlled fork child making no new inheritable allocations outside stdio. Two transient pipe descriptors are required. Tables above 65,536 slots are refused. Disposable Windows and WSL harnesses were removed.

Agent: Codex

Started: 2026-12-22 21:45:20 +08:00

Completed: 2026-12-22 22:01:11 +08:00

## Requirements

- [x] Fail closed on unproved macOS descriptor exclusion and isolate test controls.
- [x] Exercise the actual gate, descriptor, control and registered settlement boundaries.
- [x] Verify locally, push and dispatch focused native verification for both architectures.

## Scope and authority

Started clean after fetching origin. HEAD and `origin/feat/se2-host-safety` were both [8ae10767fae4338f604475c378a01f87f25b437b](eval-se2-h-e2-host-safety-1222-2123.md). Only E2 findings 3 and 6 are in scope. I confirmed the amended authorities in `../gev-docs` against the E2 SHA-256 values at entry and again after local verification.

| File | SHA-256 |
| --- | --- |
| `context/SE2-H-IMPLEMENTATION-PLAN-PI.md` | `09C5E6DD3FC2AE3BF80ED9F9B2443D14ADC630E90D4EDC5DB7CA0E4E6EC92F20` |
| `SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md` | `FC77E1D7616C70F9A6136A60817BCF2DBA774330B23AF2BE6D403262E2E15E27` |
| `SE0-FINAL-AMENDED-SPECIFICATION.md` | `2028C9376439706564A9CB5D8A08BD470A67A0F0E238A807121B51705B670224` |

Plan A1 retains the physical Ctrl+Break and terminal-default deferrals. Plan A2 and R2 A1 retain the Windows admission and native enforcement decisions. Plan A3 and R2 A2 accept the initial Unix resource limitation while keeping H3 and lifecycle requirements. No Windows or Linux production behavior, policy, launch participant or enablement changes. SE3 still owns race-free single execution including unresolved custody and the deferred lifecycle and launch obligations.

## Finding 3 and pre-edit XNU review

I reproduced the old failure with the exact Rust combiner extracted from the starting tree. Highest 12, missing system cap and later hard limit 64 returned 64, excluding fd 200 from the sweep. This is a source-level counterexample. No native leak is claimed.

I checked Apple XNU `xnu-11417.140.69` before coding. The review ruled out depending on any one of the following.

- A short [list fill](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/proc_info.c#L490-L550) can reflect the kernel's earlier slot count. Growth before the locked walk defeats a userspace spare-space test.
- Moving limit reads earlier misses a [pending expansion](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L1177-L1263) that drops the lock with an old limit. Even a parent capacity snapshot before fork misses later expansions. Privileged system-limit stability would be an additional premise.

Instead [fdt_fork](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L929-L1007) allocates a private table and copies only slots within it. A still-reserved slot is skipped. A completed allocation copied at any index must be inside that table. Later parent allocations cannot enter it. [proc_pidbsdinfo](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/proc_info.c#L790-L802) exposes `fd_nfiles`, allocated slots, as `pbi_nfiles`. The [fixed-size response](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/proc_info.c#L2239-L2275) is queried once in the parent for its owned, unreaped child.

The parent creates a dedicated CLOEXEC pipe under the shared gate. The child cannot exec before receiving the exclusive bound. No stdin reuse or libproc access from the child. Exact byte count, matching PID, representability, a 65,536-slot ceiling and coverage of the private pipe and handshake writer are required. Larger tables are refused whole. A short or failed query closes the writer without a grant. The parent keeps its reader through the one four-byte write to prevent SIGPIPE on early child exit. A short transfer, invalid bound or unexpected marking failure uses the unchanged eight-byte stage-8 reporting path. The child marks [3, bound) except the already CLOEXEC writer, skips EBADF and allows eight EINTR retries per slot before failing. Worst case at most 65,533 positions and nine attempts per position. The cap is a local safety budget, independent of OS limits.

Assumptions include the reviewed XNU slot-count semantics, normal owned-child identity, no foreign fork-child hooks or signal handlers adding inheritable descriptors, and exclusive ownership of the executor's pipes. A change to count semantics would invalidate the proof. The controlled child can only duplicate onto 0/1/2. An unavailable child query or insufficient space for two extra transient fds can now refuse a command. No fallback to enumeration or limits.

## Finding 6 and local evidence

- The test forces successful non-CLOEXEC duplication to 200 from another thread after all pipes are prepared, lowers both limits to 64 and holds that exact fd through fork. The gated shell must see it closed and a raw exec control must see it open. No kernel race is claimed to have been forced inside XNU.
- At real pipe creation, before the first CLOEXEC mark, a competitor must observe contention and an ungated exec must see the real writer. The competitor then takes the gate, checks the same fd in a stranger and releases the command via a file. Holding the gate across wait would prevent success.
- Registered cases check pre-fork cancellation, expiry and both together with a fork counter. After fork a control observed during the table query withholds the grant. The parent keeps only its private writer until settlement so the supervisor observes the stop without a synthetic handshake error. Cancellation wins over expiry. Cancellation after the last check can still race execution as in the accepted Unix contract.
- A one-slot registry must show rollback with no report before fork or Reclaimed with known leader exit and zero live members after fork, no unresolved token, capacity reuse and Drained shutdown. Tests also cover short query, exact sentinel EINTR, EIO, stage 8 and recovery. The new and C2-specific controls require macOS and `test-support`.
- Two extracted Rust validator tests passed with a two-field stand-in for the BSD struct, including the 200-in-256 case, wrong identity, malformed lengths and over-budget refusals. In a scratch Cargo harness the actual executor, registry, gate and native test source type-checked for both `aarch64-apple-darwin` and `x86_64-apple-darwin` with the matching Rust standard libraries and libc 0.2.191. It used a reduced dependency manifest and a trimmed logging module. Both ordinary builds passed. A negative ARM64 check confirmed the test imports were unavailable without the feature.
- An isolated WSL ext4 harness exercised the Darwin gate, private pipe, real fork, exec, control, cleanup and custody paths with Linux FDSize standing in for the Darwin query and Linux signal and group observation. All 18 focused cases passed in the default harness. The unmodified Linux executor modules also passed a separate Cargo check. These are local model and compilation results only. No native macOS results have been collected for C3. No full CI, packaging, merge or SE3 work.

## Original prompt

```text
Take ownership of SE2-H-C3 and resolve the remaining host-safety blockers identified in your H-E2 evaluation.

Follow Flowork.

Work from the current feat/se2-host-safety tip containing your evaluation record. Confirm the starting revision and authoritative specification amendments.

You already understand the remaining findings 3 and 6. Resolve them directly rather than preparing another implementation plan for a different agent.

Prioritize a simple, defensible macOS descriptor-exclusion guarantee over preserving the existing mechanism or supporting every fallback.

You may revise the macOS descriptor-bound mechanism if necessary, provided you preserve the accepted lifecycle, handshake, stdio, cancellation, cleanup, custody and shared launch-gate contracts.

Fail closed when the required guarantee cannot be established.

Address:
- The allocation-limit lowering counterexample.
- Kernel-side short inventory responses and pending allocations.
- Deterministic verification at actual production boundaries.
- Deadline expiry and cancellation precedence.
- Registered custody settlement.
- Isolation of fault-injection controls behind test-support.

Do not reopen the five accepted H-E1 findings or change Windows/Linux production behavior, approved resource policies, or host-enablement boundaries.

Review your own proposed mechanism against the relevant XNU implementation before coding. Challenge its assumptions and construct counterexamples before declaring it sufficient.

Run targeted local verification and dispatch focused native macOS verification on both architectures. Stop polling after dispatch.

If the existing architecture cannot provide a defensible guarantee, report that limitation rather than accumulating speculative fixes.

No full CI, release packaging, merge or SE3 implementation.

Archive the correction record, commit and push. Report the exact implementation SHA, verification evidence, remaining assumptions and native workflow run ID.
```
