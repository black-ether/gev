# SE2-H3b-L — Linux Descriptor Inheritance Safety (implementation record)

- Started: 2026-12-21 23:54 +0800 (assignment), implementation from
  23:56 +0800.
- Starting revision (verified): `44896a0e45f74ba12fbc69b8104d82ee4449813c`
  — local HEAD, `origin/feat/se2-host-safety` and worktree state all
  confirmed equal/clean before the first edit.
- Scope: Linux only. No macOS closure or gate, no extension
  forward-inheritance change, no Windows change, no lifecycle or
  custody change, no new dependency, no CI, no merge.

## What changed

- `ai/src/exec/unix.rs` (only production file):
  - `STAGE_CLOSE_FDS = 8` added to the pre-exec handshake stages,
    with its `stage_name` arm ("close unrelated descriptors") and
    its entry in the parent-side valid-stage set, so a closure
    failure classifies as `SpawnFailed` through the existing
    handshake — never as exec failure, timeout or success.
  - `close_unrelated_descriptors(error_write)` (Linux only): two
    `close_range` ranges — `[3, error_write)` and
    `(error_write, u32::MAX]` — issued as the raw syscall
    `libc::syscall(libc::SYS_close_range, …)` per H3a-R1. The raw
    form avoids the pinned libc 0.2.191 `close_range` wrapper
    (exposed only for linux-gnu, not musl; would also couple the
    binary to glibc ≥ 2.34's symbol). `SYS_close_range` was
    verified in the pinned libc sources for every Linux target
    architecture (436 on all, with the mips/mips64 offset and x32
    bit carried by the per-arch constants themselves).
  - Call site in `exec_child`: after `chdir`, immediately before
    `execve` — the one point where every other setup descriptor
    has been consumed (dup2'd onto 0/1/2) or closed. Ordering
    otherwise unchanged: setsid → signal reset → dup2 stdout →
    dup2 stderr → dup2 stdin → chdir → **close_range** → execve.
  - Module documentation updated: the pre-H3 statement that the
    child inherits unrelated host descriptors now applies to
    non-Linux platforms only; the Linux closure and its
    fail-closed requirement are recorded there.
- `ai/tests/se2h3b_linux.rs` (new): the ten mandatory native test
  groups, 11 tests. Descriptor-sensitive tests serialise on a
  file-local mutex; limit changes and seccomp filters run only in
  re-exec'd fixture processes, never in the shared runner.

## Closure ordering and preserved state

At the closure point the child holds exactly: 0/1/2 (the merged
output pipe on 1 and 2, the stdin pipe on 0), the handshake writer,
and any unrelated inherited descriptors. The two ranges close
everything ≥ 3 except the handshake writer. The writer is CLOEXEC
(unchanged) and closes at successful `execve`; the parent reads
its EOF as exec success, as before. `close_range` is a bare
syscall — async-signal-safe, no allocation, no libc state — and
runs after all other child setup, so setsid, signal sanitising,
dup2, chdir and their failure stages are untouched.

## Failure behaviour

Any nonzero `close_range` return — `ENOSYS` (pre-5.9 kernel),
`EPERM` (syscall filter), or anything else — writes the existing
8-byte handshake record with `STAGE_CLOSE_FDS` and the real errno,
and the child exits via `write_child_error` without executing.
The parent reports `SpawnFailed("close unrelated descriptors
failed: …")`. There is no descriptor-limit fallback (H3a-R1 proved
both soft- and hard-limit-bounded loops defective). Test 10 proves
the shape natively for both `EPERM` and `ENOSYS`: SpawnFailed, the
command's marker file never created, cleanup `Complete`, no
custody retained.

## Reverse inheritance (Linux)

No gate added — no evidence of a remaining non-atomic window.
Audit of every descriptor creation/duplication path in
`ai/src/exec/unix.rs` (source inspection at the starting revision):
`pipe2(O_CLOEXEC)` for all pipes, `F_DUPFD_CLOEXEC` for lifting,
`dup2` only onto 0/1/2 inside the child. Test 8 is the behavioural
check: a stranger spawned during a running execution sees an fd
inventory identical to its pre-execution baseline (25/25 spawns).

## Compatibility (release handoff note)

**Linux shell execution now requires an available and permitted
`close_range` syscall — normally Linux kernel 5.9 or newer.** On
an older kernel, or in an environment whose syscall filter denies
`close_range`, shell execution fails closed with `SpawnFailed`;
all other gev functionality is unaffected. This is a requirement
of the shell-execution feature only, **not** a new minimum kernel
requirement for gev as a whole. Recorded here and in the
`ai/src/exec/unix.rs` module documentation.

## Verification (native Linux, this VM)

- New suite `se2h3b_linux`: **11 passed / 0 failed**, runner exit
  0 (log `/tmp/h3b_run3.log` during the session). Covers mandatory
  tests 1–10: non-CLOEXEC file+socket closure (1), stdio usable
  (2), handshake EOF on success (3), chdir/execve stages intact
  (4), fds 300/1023 closed (5), above lowered soft limit (6,
  fixture), above lowered hard limit (7, fixture), concurrent
  stranger spawns capture nothing (8), unsafe positive controls —
  uncontrolled fork/exec inherits the sentinel, non-CLOEXEC pipe
  inheritance delays EOF ~1 s vs immediate with CLOEXEC (9),
  seccomp-injected EPERM and ENOSYS both fail closed (10).
- Regression: full gev-ai lib + all integration suites, runner
  exit 0, **0 failed in every suite** (measured, log
  `/tmp/h3b_regression.log` during the session): lib 450,
  ai_client 12, ai_host_proof 5, ai_real_provider 2 (1 ignored
  suite separate), ai_session 16, ai_stored 3, c1_downgrade_gate 1,
  se1_collector suites 1 + 44 (se1_shell), se2a1_unix 17,
  se2a1_unix_probes 5, se2a1_unix_reclamation 5, se2a2_unix 18,
  se2a3_unix 51, se2h2_unix 7, se2h3b_linux 11 — 652 passing test
  lines in total. The new suite was re-run after its formatting
  pass: 11/11, exit 0.
- CLI check: `cargo check` in `cli/` (builds gev-ai + gev-cli)
  exit 0.
- Formatting/whitespace: `git diff --check` clean. The new test
  file is `rustfmt --check`-clean. `ai/src/exec/unix.rs` carries
  pre-existing rustfmt drift at the starting revision (29 hunks,
  none in this change's regions — verified by line range); the
  drift was left untouched rather than reformatting unrelated
  code.

### Session note (test defect found and fixed during verification)

The first two suite runs hung. Cause was in the new test code,
not the implementation: the seccomp fixture's BPF return constant
was written as `0x16` (`BPF_RET|BPF_A`, return-the-accumulator)
instead of `0x06` (`BPF_RET|BPF_K`), so the filter returned the
accumulator (436) as its action — action 0, kill-thread — and the
fixture's test thread died by SIGSYS while the harness waited.
Diagnosed from a live `strace` (premise `close_range` call
"killed by SIGSYS"); fixed to `0x06`, after which the premise
check and both injected-failure tests pass. A second latent test
defect was fixed in the same pass: the EOF positive control built
its `CString`s after `fork()` (malloc-lock deadlock risk in a
multithreaded harness); they are now built before the fork, and
the EOF wait is poll-bounded so a broken control fails instead of
hanging.

## Requirements checklist

- [x] Exact HEAD, remote revision and clean worktree verified at
  `44896a0`.
- [x] Linux forward closure in `exec_child` via raw
  `syscall(SYS_close_range)`; 0/1/2 and the CLOEXEC handshake
  writer preserved; ordering and async-signal safety preserved.
- [x] `STAGE_CLOSE_FDS` through the existing handshake; any
  failure (incl. ENOSYS, EPERM) fails closed before exec; no
  limit fallback.
- [x] Raw syscall and constants verified against the pinned libc
  for all supported Linux architectures.
- [x] Reverse inheritance: atomic CLOEXEC acquisition preserved
  and audited; no Linux gate introduced.
- [x] Mandatory native tests 1–10 implemented and passing.
- [x] Limit changes only in isolated subprocess fixtures.
- [x] Affected regression suite, CLI checks, fmt and whitespace
  checks (results above).
- [x] Compatibility restriction documented (this record +
  module docs), scoped to shell execution only.
- [x] Boundaries respected: no macOS, extension, Windows,
  lifecycle, dependency, CI or merge changes.

## Original prompt (SE2-H3b-L, 2026-12-21)

# SE2-H3b-L — Linux Descriptor Inheritance Safety

Branch: `feat/se2-host-safety`

Required starting revision: full committed SHA corresponding to `44896a0`.

Verify exact HEAD, remote revision and clean worktree.

H3a and H3a-R1 research are accepted. This assignment authorizes Linux implementation only.

## Required context

Read:

- Repository workflow instructions and MAP.md.
- Accepted revised SE2-H implementation plan.
- `tasks/archive/audit-se2-h3a-descriptor-inheritance-1221-2321.md`, including the R1 correction.
- Archived H3a native probes.
- Current Unix executor implementation and tests.

## Implementation

Implement Linux forward descriptor inheritance protection inside the existing exec_child path.

Use the raw `syscall(SYS_close_range)` mechanism established by H3a-R1.

Close all unrelated descriptors using ranges that preserve:

- Standard descriptors 0, 1 and 2.
- The exec-error handshake writer until successful exec.

The handshake writer must remain CLOEXEC.

Preserve existing child setup ordering, async-signal safety, error reporting, process group creation, signal handling and execution semantics.

Introduce STAGE_CLOSE_FDS through the existing setup failure handshake.

Any close_range failure must fail closed before exec, including ENOSYS and permission-related failures.

Do not implement a descriptor-limit fallback.

Verify the raw syscall and constants against supported Linux target architectures and the pinned libc dependency.

## Reverse inheritance

Preserve the existing atomic CLOEXEC descriptor acquisition.

Verify all Linux descriptor creation and duplication paths used by the executor.

Do not introduce a Linux-wide spawn gate without evidence of a remaining non-atomic acquisition window.

## Mandatory native Linux tests

1. Deliberately opened non-CLOEXEC file and socket descriptors do not survive shell exec.
2. Standard descriptors remain usable.
3. Successful exec closes the handshake writer.
4. Setup failure remains correctly reported.
5. High-numbered descriptors are closed.
6. Descriptors above a subsequently lowered soft limit are closed.
7. Descriptors above a subsequently lowered hard limit are closed.
8. Concurrent unrelated subprocess creation does not capture executor pipe descriptors.
9. Unsafe positive controls demonstrate that the inheritance tests detect the intended hazards.
10. Injected close_range failure produces SpawnFailed, never executes the command, and leaves no outstanding resources.

Use isolated subprocess fixtures for descriptor-limit changes. Do not lower limits in the shared test runner.

Preserve accepted Unix lifecycle, cancellation, timeout, output and cleanup regression coverage.

## Compatibility documentation

Document that Linux shell execution requires an available and permitted close_range syscall, normally Linux kernel 5.9 or newer.

Older kernels or environments denying the syscall must fail closed for shell execution.

Do not imply that this is a new minimum kernel requirement for all gev functionality.

Record the restriction in the appropriate compatibility documentation and release handoff.

## Boundaries

- No macOS closure implementation.
- No macOS launch gate implementation.
- No extension forward-inheritance changes.
- No Windows changes.
- No generic Unix launcher abstraction.
- No executor lifecycle or custody redesign.
- No H4 implementation.
- No new dependencies.
- No full CI or merge.

## Verification

Run native Linux tests from a native Linux filesystem.

Run the affected Unix executor regression suite, relevant CLI checks, formatting and whitespace checks.

Initial active implementation budget: 10–15 minutes, excluding compilation and native verification.

Archive the task record, commit and push.

Report exact revisions, changed files, descriptor closure ordering, failure behavior, compatibility implications, native results and elapsed time.

Stop awaiting review. Do not begin macOS implementation.
