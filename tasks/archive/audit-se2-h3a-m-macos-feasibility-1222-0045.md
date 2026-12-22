# SE2-H3a-M — Native macOS Descriptor Closure Feasibility (research record)

- Started: 2026-12-22 00:40 +0800 (assignment). Starting revision
  verified: `33614daee5ac9c0828ea0cb3c87eab708c2c76a8` (= `33614da`,
  H3b-L), HEAD equal, worktree clean, branch `feat/se2-host-safety`.
- Scope: macOS research fixtures + targeted native verification
  only. No production changes on any platform, no production gate,
  no new dependencies, no full CI, no merge.

## What was delivered

- `ai/tests/se2h3a_macos_probes.rs` — bounded research fixtures,
  `#![cfg(target_os = "macos")]`, every test `#[ignore]`d so the
  file can never enter a normal suite run. Case mapping
  (assignment → H3a-R1): m1 → M1, m2 → M2′, m3 → M2′(3)/M4/M5,
  m4 → M3; the optional M6 check is folded into m1.
- `.github/workflows/h3a-macos-probes.yml` — targeted workflow,
  matrix `macos-15` + `macos-15-intel` (the exact runner labels
  test.yml already uses), 25-minute job timeout, runs only the
  probe target with `--ignored --nocapture --test-threads=1`,
  uploads the full output as an artifact per runner.
- Fixture commit: `ebb78e4`. Trigger commit: `f17bcb2`.
- **Native run: run ID `50850043136`**, event push, head
  `f17bcb233212537a5804add53614464c5c9f66f3`, status
  `in_progress` when recorded. Output artifact:
  `h3a-macos-probes-macos-15` / `h3a-macos-probes-macos-15-intel`.

## Trigger deviation (recorded, deliberate)

`gh workflow run` returned 404: GitHub only enables
`workflow_dispatch` for workflows present on the **default
branch**, and this file exists only on `feat/se2-host-safety`.
The existing targeted mechanism (test.yml `scope=unix-dev`) runs
a fixed list of named test targets and cannot run these probes.
Smallest equivalent: the workflow also carries a `push` trigger
scoped to this one branch and to the two probe files, so it
fires only when the research fixtures themselves change. The
workflow header records that the push trigger should be removed
once the file reaches the default branch and dispatch works.

## Probe design (commands and fixtures)

Runner step: `cargo test --test se2h3a_macos_probes -- --ignored
--nocapture --test-threads=1` (working directory `ai/`).

- **m1_platform_primitives** — uname + `sw_vers`; `dlsym` probes
  for `close_range`, `closefrom`, `pipe2` (absence is native
  evidence; `posix_spawn` as present-sanity); RLIMIT_NOFILE,
  `sysconf(_SC_OPEN_MAX)`, `kern.maxfilesperproc`, `kern.maxfiles`
  read via `sysctlbyname`; pipe()+fcntl CLOEXEC round trip;
  `proc_pidinfo(PROC_PIDLISTFDS)` self-enumeration must contain a
  known sentinel; M6: `posix_spawn` of a checkfd helper with and
  without `POSIX_SPAWN_CLOEXEC_DEFAULT` against a non-CLOEXEC
  target (control must inherit, flagged must not). All libc
  symbols used were first verified against the pinned libc
  0.2.191 Apple module (`proc_pidinfo`, `PROC_PIDLISTFDS`,
  `proc_fdinfo`, `KERN_MAXFILESPERPROC`, `sysctlbyname`,
  `POSIX_SPAWN_CLOEXEC_DEFAULT=0x4000` all present; `F_CLOSEM`
  present only for NetBSD in that crate — not Apple).
- **m2_descriptor_bound** — sentinel dup2'd to fd 300 inside
  re-exec'd fixture processes (limit changes never touch the
  test-runner process): soft lowered to 64, and soft+hard lowered
  to 64, in separate fixtures. Each reports survival, whether
  `proc_pidinfo` enumeration still sees the sentinel, and whether
  the proposed combined bound B = max(kern.maxfilesperproc,
  finite hard RLIMIT_NOFILE, highest enumerated fd + 1) covers it.
  The fixture asserts *consistency* (survival ⇒ enumeration sees
  it and B covers it), not a predetermined Darwin behaviour.
  Parent side also records enumeration failure behaviour
  (invalid pid; one-entry buffer truncation).
  `kern.maxfilesperproc` **lowering was not attempted**: it is
  machine-wide and privileged, the runners are shared
  infrastructure, and no isolated disposable environment was
  authorized. Recorded as OUTSTANDING below.
- **m3 sweep** — the proposed CLOEXEC marking sweep
  (`fcntl(F_SETFD, FD_CLOEXEC)` over [3, B), EBADF skipped, EINTR
  retried, any other error fails closed) in fixtures:
  sparse — fork child mirroring `exec_child` ordering (dup2
  stdio first, sweep last) exec'ing `/bin/ls /dev/fd`; sentinels
  file@50 and socket@51 must not appear, 0/1/2 must, handshake
  must reach EOF with no record; failure variant — a deliberately
  broken sweep (invalid fcntl command) must produce the
  `{stage=8, errno}` handshake record and never exec;
  dense — a fixture process opens ~5,000 descriptors and reports
  opened count, highest fd, B and its components, sweep wall
  time and syscall count (B−3), then verifies stdio and the
  preserved fd are unmarked and a high sentinel is marked.
  EINTR was not injected (no mid-sweep signal delivery); the
  retry is by construction and is recorded as such in the output.
- **m4_reverse_inheritance** — scratch fixtures only: a creator
  thread loops pipe() → publish read fd → 2 ms window → fcntl
  CLOEXEC → close; stranger processes are re-exec'd checkfd
  helpers (exit 42 iff the target fd is open as a pipe in the
  exec'd image). Positive control (pipe held non-CLOEXEC) must
  capture ≥ all-but-2 of 15; ungated race must capture ≥ 1 of up
  to 300; gated variant (scratch mutex: creator holds across
  pipe+window+fcntl, stranger holds across spawn only, never
  across wait) must capture 0 of ≥ 50. EOF harm: a stranger
  inheriting a non-CLOEXEC writer must delay reader EOF ≥ 900 ms
  (sleep 1), CLOEXEC writer < 500 ms.

Local verification possible from this Linux VM: the file parses
and compiles as an empty crate under the macOS cfg (exit 0);
the macOS-gated body is type-checked for the first time by the
runner — a compile failure there is a fixture defect, to be
fixed and re-dispatched, not evidence about the platform.

## Native observations (run 50850043136, both jobs completed)

Added 2026-12-22 after Jojo asked for the failure to be checked.
Source: the two job logs of run `50850043136` (identical in
structure; figures below are per-runner where they differ).

Environment: macos-15 = macOS 15.8.3 (24H241), Darwin 24.6.0,
arm64; macos-15-intel = x86_64 (same OS family). Runner limits:
RLIMIT_NOFILE soft 10240, hard INF; kern.maxfiles 30720;
kern.maxfilesperproc 10240 (arm) / 46080 (intel, derived from
the dense sweep's syscall count).

- **M1**: `close_range`, `closefrom`, `pipe2` ABSENT by dlsym on
  both runners; `posix_spawn` present. pipe()+fcntl CLOEXEC
  round trip OK. `proc_pidinfo` self-enumeration contains the
  sentinel; note the sizing call overestimates (1360 bytes
  offered, 96 bytes = 12 entries actually returned on arm) —
  enumeration code must size from the second call's return, as
  the fixture does.
- **M1/M6 — THE one failure**: the control `posix_spawn` (no
  flag) reported helper_exit=0, expected 42. Root cause is a
  fixture defect, not platform behaviour: the posix_spawn argv
  omitted `--ignored`, so the re-exec'd harness *skipped* the
  `#[ignore]`d checkfd helper and exited 0 without checking
  anything (the nested "test m4_checkfd_helper ... ignored" line
  is visible in the log). The flagged direction therefore also
  had no valid evidence in this run — its exit 0 was vacuous.
  M4's spawns included `--ignored`, which is why M4's identical
  check worked. Fix: `538c57f` adds the missing argument;
  re-dispatched as run `50944224127` (in progress at this
  correction). M6 evidence is pending that run.
- **M2**: CONSISTENT on both runners, both modes. The fd-300
  sentinel survives soft→64 and soft+hard→(64,64) lowering
  (`setrlimit` rc=0 in both), `proc_pidinfo` still enumerates
  it, and the combined bound covers it (10240 via
  kern.maxfilesperproc; the lowered hard limit of 64 does not
  drag the bound down because the bound takes the max of its
  components). `proc_pidinfo` on an invalid pid returns 0 with
  errno 3 (ESRCH); a one-entry buffer returns exactly one entry
  (8 bytes).
- **M3**: SPARSE_OK on both (exec'd image held fds 0,1,2 plus
  ls's own two; sentinels at 50/51 gone). FAILURE_OK: handshake
  record (stage 8, errno 9) and no exec — note the errno is
  EBADF, not the EINVAL the fixture author expected: Darwin's
  fcntl validates the descriptor before the command, so the
  broken sweep's first failure is at the first closed fd. The
  reporting path is what was under test and it is proven.
  DENSE_OK: 5,000 descriptors opened; sweep cost **2.157 ms**
  (arm, bound 10240, 10,237 syscalls) and **26.731 ms** (intel,
  bound 46080, 46,077 syscalls) — tens-of-ms order or better,
  inside the M5 threshold.
- **M4**: positive control 15/15 captures on both runners;
  ungated race **228/300** (arm) and **240/300** (intel)
  captures — the pipe()/fcntl window is wide open on native
  macOS; gated **0/200** on both; EOF harm 1.018 s / 1.130 s
  (non-CLOEXEC writer) vs 544 µs / 491 µs (CLOEXEC).

Net: every M5 condition except M6 is met on both runners. M6
awaits run `50944224127`.

**Closing update (2026-12-22):** run `50944224127` completed
**success on both runners** — all 6 probe tests pass. M1/M6 now
has real evidence: control spawn inherits the target
(helper_exit=42), `POSIX_SPAWN_CLOEXEC_DEFAULT` strips it
(helper_exit=0). Repeat figures on arm: dense sweep 2.004 ms,
ungated race 236/300, gated 0/200, M2 CONSISTENT both modes.
With that, **all M5 conditions are met on both runners**; the
conditional recommendation in this record is confirmed, subject
to the outstanding sysctl-lowering item under Unresolved
limitations.

## Unresolved limitations (regardless of probe outcome)

1. `kern.maxfilesperproc` lowering: untested — needs an isolated
   disposable macOS environment with explicit authorization.
   Until tested, the combined bound's coverage rests on the
   enumeration component (highest open fd + 1) for any descriptor
   that survives a lowering, which is exactly what M2's fixtures
   check for the soft/hard-limit cases.
2. EINTR during the sweep: reasoned (retry loop), not injected.
3. Sweep behaviour under a bound above ~16k and in a process
   with descriptors above the *current* kern.maxfilesperproc
   (e.g. inherited from a parent started under a higher value)
   is covered only insofar as the enumeration component of B
   sees those descriptors in the sweeping process itself.
4. Gate evidence covers the three H3b CLI participants by
   construction of the scratch fixture pattern (creator/stranger
   roles), not the production call sites themselves.

## M5 — recommendation (conditional, to be confirmed against the artifact)

The H3a-R1 strategy stands as the recommendation **iff** the
artifact shows, on both runners: M1 — close_range/closefrom/pipe2
absent, CLOEXEC_DEFAULT effective; M2 — CONSISTENT for both soft
and hard lowering; M3 — SPARSE_OK, FAILURE_OK, DENSE_OK with a
dense sweep cost that is small against a dispatch budget
(the Linux analogue measured ~37 ms at bound 61,437 in H3a; a
macOS figure in that order is acceptable, a figure approaching
a second is not); M4 — race reproduced ungated, 0 captures
gated, EOF harm demonstrated. In that case the smallest
defensible macOS strategy remains: in-child CLOEXEC marking
sweep bounded by B (with the enumeration component mandatory,
not optional), STAGE_CLOSE_FDS fail-closed, and the shared host
launch gate with the R1.2 spans.

If M2 reports INCONSISTENT, or the dense sweep cost is
disproportionate, the bound/sweep design must not be implemented
on the strength of the remaining tests passing — the unresolved
item returns to design review with the artifact as evidence.
The sysctl-lowering gap (limitation 1) does not by itself block
implementation if M2 is CONSISTENT, because the enumeration
component is the load-bearing part of B for surviving
descriptors; it remains a recorded residual, not a waiver.

## Requirements checklist

- [x] Exact starting revision verified (`33614da`), clean worktree.
- [x] M1–M4 fixtures implemented, bounded, research-only.
- [x] Targeted workflow reusing existing runner labels; no full
  test or packaging matrix triggered.
- [x] Run dispatched and run ID recorded; no polling loop.
- [x] sysctl lowering not attempted on shared infrastructure;
  recorded outstanding with its authorization requirement.
- [x] Boundaries respected: no production changes anywhere, no
  production gate, no new dependencies, no H4, no merge.

## Original prompt (SE2-H3a-M, 2026-12-22)

# SE2-H3a-M — Native macOS Descriptor Closure Feasibility

Repository: gev

Branch: feat/se2-host-safety

Required starting revision: full committed SHA corresponding to `33614da`.

H3b-L is accepted at the checkpoint level.

This assignment authorizes macOS research fixtures and targeted native verification only.

## Required context

Read:

- Repository workflow instructions and MAP.md.
- Accepted SE2-H implementation plan.
- H3a report and R1 correction.
- H3b-L archived task record.
- Existing macOS CI configuration.

## Objective

Resolve the outstanding macOS descriptor closure strategy using native Darwin evidence before authorizing production implementation.

## Native probes

Implement bounded research fixtures covering the outstanding H3a-R1 macOS cases.

### M1 — Platform primitives

Verify the actual availability and behavior of the proposed descriptor closure and CLOEXEC mechanisms on supported macOS runners.

Record OS version, architecture and relevant SDK information.

### M2 — Descriptor closure bound

Open high-numbered sentinel descriptors and investigate their survival after:

- Lowering the soft descriptor limit.
- Lowering the hard descriptor limit.
- Lowering kern.maxfilesperproc, only where authorized and safe.

Verify parent-side descriptor enumeration through proc_pidinfo, including completeness, buffer sizing and failure behavior.

Evaluate whether the proposed combined closure bound covers existing descriptors.

Do not assume that an allocation limit is an inventory bound.

Do not change machine-wide sysctl settings on shared infrastructure. Any privileged experiment must use an isolated disposable environment with explicit authorization. Otherwise record it as outstanding.

### M3 — Sweep correctness and cost

Measure the proposed CLOEXEC marking sweep.

Verify:

- Standard descriptor preservation.
- Handshake writer preservation until exec.
- High-numbered descriptor exclusion.
- Successful exec and setup-failure behavior.
- EBADF, EINTR and unexpected error handling.

Measure sweep cost using sparse and approximately 5,000-descriptor tables, recording the actual descriptor ceiling and syscall count.

Keep resource use bounded.

### M4 — Reverse inheritance

Reproduce the non-atomic pipe/fcntl inheritance window on native macOS.

Verify the proposed shared launch gate prevents the tested race.

Include an unsafe positive control and demonstrate that an unrelated inherited pipe writer can delay EOF.

Use scratch fixtures rather than production gate implementation.

### M5 — Implementation recommendation

Based on native evidence, recommend the smallest defensible macOS closure strategy.

Explicitly identify any unresolved closure guarantee, performance concern or platform restriction.

If the proposed bound cannot be justified, do not recommend implementing it merely because the tests pass.

## Execution

Use a narrowly scoped, manually triggered macOS research workflow or an equivalent existing targeted CI mechanism.

Reuse existing runner configurations.

Do not trigger the full project test or packaging matrix.

Provide bounded fixture execution and workflow timeouts.

Capture native output as a research artifact.

If native execution cannot be completed within the active session, push the research fixtures, dispatch the targeted workflow, record its run ID and stop. Do not spend the remaining session repeatedly polling CI.

## Boundaries

- No production macOS implementation.
- No shared production launch gate implementation.
- No Linux or Windows production changes.
- No new dependencies.
- No H4 implementation.
- No full CI or merge.

Initial active budget: 10–15 minutes, excluding remote runner execution.

Archive the research task, exact revisions, probe commands, native observations, unresolved limitations and final recommendation.

Stop awaiting design review.
