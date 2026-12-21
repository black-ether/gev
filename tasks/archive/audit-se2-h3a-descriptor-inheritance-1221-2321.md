# SE2-H3a — Unix Descriptor Inheritance Feasibility

- Agent: Ether
- Started: 2026-12-21 23:21:54 +0800
- Completed: 2026-12-21 23:38:00 +0800
- Baseline: `feat/se2-host-safety` at `e96397132ea3d6acb160d607fd4fab1d132a524d` (verified: branch tip equals the required baseline; worktree clean before this record and the probe artifacts were added).
- Elapsed: ~16 agent-run minutes for audit, probes and report (within the plan's 10–25 minute checkpoint budget), excluding no compilation of production code (none was built or changed).

## Report

- Outcome: done. H3a audit, native Linux probes and macOS feasibility research complete; an implementation-ready H3b design is specified below. No production code changed; nothing merged; no CI dispatched.
- What changed: this archived record/report and the probe artifacts under `tasks/archive/se2-h3a-probes/` (`probe_fd.c`, `run.sh`, `probe-output.txt`). Research artifacts only, committed and pushed on `feat/se2-host-safety` as authorised.
- How: source audit of the five named launch surfaces plus dependency lockfile at `e963971`; pinned-dependency source inspection (libc 0.2.191); bounded native Linux C probes run on this VM (kernel 7.0.0-58-generic, x86_64, native ext4); macOS primitives settled from platform documentation and the pinned libc surface, labelled as unverified-on-macOS throughout.
- Verification: probe results are measured on Linux and reproduced by `tasks/archive/se2-h3a-probes/run.sh`; every macOS statement is labelled [doc] (documented platform behaviour), [src] (verified in source available here) or [hypothesis] (requires the native macOS cases in §7).
- Left over: all macOS-native verification (cases M1–M6, §7) is outstanding by construction — it cannot be performed from this Linux VM. H3b is not begun. Two design decisions are flagged for the H3a review: the gate-wiring scope in §5.3 and the Linux `close_range` fallback behaviour in §4.1.

---

# H3a Report

## 1. Current descriptor lifecycle and identified hazards

### 1.1 Executor descriptor lifecycle (source-verified at `e963971`)

`ai/src/exec/unix.rs`, `execute_process` (parent) and `exec_child` (child):

1. **Creation.** `SpawnPipes::new` (`unix.rs:1364`) creates three pipes —
   merged output, exec-error handshake, child stdin — via `make_pipe`
   (`unix.rs:1381`): `pipe2(O_CLOEXEC)` on Linux/Android (`:1394`),
   `pipe()` + `fcntl(F_SETFD, FD_CLOEXEC)` elsewhere (`:1396`, `:1301`).
   The stdin write end is dropped immediately (EOF semantics). Read ends
   are set nonblocking in the parent only. `lift_fd` (`:1339`) raises any
   pipe end that landed at fd ≤ 2 to ≥ 3 via `F_DUPFD_CLOEXEC`.
2. **macOS serialisation.** On non-atomic platforms the parent holds
   `SPAWN_SERIAL` (`unix.rs:159`) from before `SpawnPipes::new` until
   after the fork and the parent's closing of the child ends
   (`:424–494`). The module documents its own limit (`:45–56`): this is
   executor-internal serialisation, **not** host-wide isolation.
3. **Fork and child setup.** `fork()` at `:458`. `exec_child` (`:1793`)
   closes the two parent read ends, `setsid()`, resets signal state,
   `dup2` output write end onto fds 1 and 2 (dup2 clears CLOEXEC on the
   targets), closes the original, `dup2` stdin read end onto fd 0,
   closes the original, `chdir`, `execve`. Every failure writes a
   `{stage, errno}` record to the handshake write end
   (`write_child_error`, `:1666`; stages `:209–215`, decoded `:1248`)
   and exits; the parent maps stages to `SpawnFailed`.
4. **Handshake lifecycle.** The handshake write end is CLOEXEC from
   creation, stays open through all child setup, and closes *at*
   `execve` — the parent reads EOF as exec success, or a stage record
   as a setup failure. It is the only descriptor besides 0/1/2 the
   child legitimately holds during setup.
5. **What the child does not do.** `exec_child` closes nothing else.
   Any other descriptor present at fork survives into the shell unless
   it happens to carry CLOEXEC.

### 1.2 Hazards

- **HZ-F1 — Forward inheritance, both platforms (real, unbounded).**
  Any host descriptor created *without* CLOEXEC is inherited by every
  shell child: files, sockets, tokens, other pipes. The executor's own
  descriptors are all CLOEXEC, so today the exposure is exactly the
  host's non-CLOEXEC residue — gev's first-party Unix code currently
  creates none in production (audit §2), but nothing enforces that,
  and any dependency or future host code that opens without CLOEXEC
  leaks silently into every command the user runs. Probe `fwd-base`
  demonstrates the mechanism: sentinel file and socket descriptors
  opened without CLOEXEC are present in the exec'd child.
- **HZ-F2 — The soft-limit trap (design hazard for the fix).** A
  closure loop bounded by the current soft `RLIMIT_NOFILE` misses
  descriptors opened before the limit was lowered. Probe `fwd-high`
  demonstrates: fds at 200 and 4000 with the soft limit lowered to 64
  survive a soft-limit-bounded loop; `close_range` removes both. Any
  loop design must use a bound that is a kernel ceiling, not the soft
  limit (gev itself never calls `setrlimit` in production Unix code —
  verified by grep at the baseline — but the child cannot rely on the
  host never having lowered it).
- **HZ-R1 — Reverse inheritance, macOS only (real, windowed).** On
  macOS, executor pipe ends exist briefly without CLOEXEC (between
  `pipe()` and `fcntl`), and `lift_fd`'s `set_cloexec` path has the
  same shape. `SPAWN_SERIAL` serialises executor against executor
  only. An unrelated fork in the window captures the ends; the
  creator's later `fcntl` does not affect the forked copies. A
  captured write end delays EOF (probe `eof`: 1.001 s delay from a
  1 s stranger; the CLOEXEC control: 0.000 s); a captured read end can
  observe output. Probe `rev-race` reproduces the pattern on Linux
  (the macOS creation pattern simulated): 117 of 119 stranger execs
  captured the pipe descriptor; with `pipe2(O_CLOEXEC)`, 0 of 116.
- **HZ-R2 — Reverse inheritance, Linux (no window found).** Executor
  acquisition is atomic (`pipe2(O_CLOEXEC)`, `F_DUPFD_CLOEXEC`); a
  stranger can only retain an executor descriptor across its own
  `execve` if the descriptor lacked CLOEXEC, which never occurs.
  Residual: a host path that forks *without* execing would hold copies
  until exit — no such path exists in first-party code (the only
  production `fork` is the executor's).
- **HZ-R3 — Extension `posix_spawn` inherits the host table.**
  `cli/src/extensions.rs:739` calls `libc::posix_spawn` with NULL file
  actions and NULL attributes: the extension child inherits every
  non-CLOEXEC host descriptor (HZ-F1 applied to extensions), and on
  macOS the spawn is itself a stranger fork for HZ-R1 whenever it is
  concurrent with a dispatch. In the one-shot CLI it is never
  concurrent with a dispatch (§2); in a future concurrent host it is
  both a victim and a capture path.

## 2. Host launch-site inventory and reachability

Reachability is judged for the **embedded CLI process** (the intended
H3 host), by concurrency with an executor dispatch, not by module.

| Site | Mechanism (Unix) | In CLI process? | Concurrent with a dispatch? | Classification |
|---|---|---|---|---|
| Executor, `ai/src/exec/unix.rs:458` | `fork`/`execve`, own pipes | Yes (when SE3 attaches it) | It *is* the dispatch | Subject of H3b |
| rrg outline, `cli/src/document.rs:473` | std `Command::new(rrg)`, `output()` | Yes | No — runs in turn preparation, sequentially within the turn flow | Gate participant (§5.3) as defence against future composition; not a live capture path today |
| Extension dispatch, `cli/src/extensions.rs:739` | raw `libc::posix_spawn`, NULL attrs | Yes (separate route) | No — `gev open`/extension routes never attach an executor | Gate participant (§5.3); HZ-R3 recorded for its own children |
| Daemon start, `cli/src/daemon.rs:1440` | std `Command` + `pre_exec` `setsid` | Separate invocation; the *serve* process is a different host | No (client process runs no turn on that route) | Deferred: daemon host gate. The serve process must adopt the gate before it hosts executors |
| macOS `ps`, `cli/src/daemon.rs:1046` | std `Command`, brief | Daemon lifecycle paths | No in the CLI process | Deferred with the daemon host |
| Editor git, `tui/src/repo.rs:207,449,478` | std `Command` on worker threads | No — editor binary | **Yes, genuinely**, against AI-panel Sessions in the editor process | Deferred: editor host gate; the strongest real-world case for the gate |
| Updater self-spawns, `cli/src/update/{seal.rs:297,transaction/images.rs:804,transaction/sweep.rs:193}` | std `Command` on `current_exe` | Yes, on update/startup routes | No — those routes never attach an executor; startup check completes before the invocation runs | Out of scope; recorded so the inventory is complete |
| Test-only spawns (`gevcard.rs:1640` `setpriv`, `aistate.rs:889`, keyring/persist/profile self-spawns) | std `Command` under `#[cfg(test)]` | No (test binaries) | — | Excluded: not production |

**Dependency launch paths.** The resolved lockfile at the baseline
contains no process-launching crate by purpose (no `open`,
`webbrowser`, opener or shell-out helpers). `rustix` (via `tempfile`)
creates descriptors CLOEXEC by design; `ignore`/`walkdir` do not
spawn; tree-sitter is in-process parsing (editor package). std-internal
spawns inside dependencies would be invisible to this audit — the
standing rule from the plan (D9) applies: a textual audit is a
tripwire, and any future dependency that spawns internally reopens
this inventory. Build scripts and proc-macros run in the build
process, never the host process.

**Concurrency fact for the embedded CLI (verified by the audit, not
assumed):** during a dispatch, the CLI process's threads are the
Session worker, the executor's supervisor/reader, and the custody
reclaimer. None of them forks. The only fork in the process is the
executor's own. On macOS today, therefore, HZ-R1 has no in-process
stranger to race with *in this host* — a property of the current
scheduling, which §5.3 deliberately does not leave load-bearing.

## 3. Native Linux probe results and reproduction commands

Probes: `tasks/archive/se2-h3a-probes/probe_fd.c` (C, no production
code), driven by `run.sh`; full output in `probe-output.txt`.
Environment: Linux 7.0.0-58-generic x86_64, native filesystem,
`RLIMIT_NOFILE` soft/hard 4096 in the probe shell. Reproduce:

```sh
cd tasks/archive/se2-h3a-probes && sh run.sh
```

Measured results (this run; counts vary slightly per run, directions
do not):

| Probe | Result |
|---|---|
| `fwd-base` (positive control) | Child exec'd with sentinel file (fd 3) and socket (fd 4) open: `fds: 0 1 2 3 4`. HZ-F1 confirmed — the probes detect the unsafe behaviour they claim to |
| `fwd-close` | With `close_range` two-range closure preserving the handshake: child reports `fds: 0 1 2` only; handshake byte delivered after closure; handshake EOF after exec (CLOEXEC) intact |
| `fwd-high` | Soft-limit loop (bound 64) leaves fds 200 and 4000 open; `close_range(3, ~0U)` leaves `fds: 0 1 2`. HZ-F2 confirmed |
| `rev-race` | macOS pattern simulated (`pipe` + 300 µs + `fcntl`): 117/119 stranger execs captured the descriptor. Production pattern (`pipe2(O_CLOEXEC)`): 0/116. HZ-R1 mechanism and the Linux immunity both confirmed. (The stranger check runs in the exec'd image — a pre-exec check would measure fork inheritance only and was corrected during probing) |
| `eof` | Captured non-CLOEXEC write end in a 1 s stranger delays reader EOF to 1.001 s; CLOEXEC control: 0.000 s |
| `sweep-bench` (cost analogue) | Marking sweep `fcntl(F_SETFD, FD_CLOEXEC)` over [3, 61440): 0.037 s; over [3, 1048576): 0.603 s; one `close_range(3, ~0U)`: 0.000002 s. Linux-measured analogue for the macOS bound question (§4.2), **not** macOS evidence |

## 4. Recommended primitives

### 4.1 Linux — `close_range`, with a hard-limit loop fallback

- **Primary:** `libc::close_range` — exposed by the pinned libc
  0.2.191 for linux-gnu (verified in the pinned crate source,
  `src/unix/linux_like/linux/gnu/mod.rs`), backed by the
  `close_range(2)` syscall (kernel ≥ 5.9). One syscall, closes to
  `~0U`, immune to HZ-F2 by construction, async-signal-safe in the
  same sense as `close(2)` (a bare syscall with no userspace state).
- **Placement (both platforms):** in `exec_child` after `chdir`,
  immediately before `execve`, when the child's live fds ≥ 3 are
  exactly the handshake writer plus foreign descriptors (the output
  and stdin originals are already closed after their `dup2`s).
  Linux form, two ranges preserving the handshake writer `hw`:
  `close_range(3, hw-1)` and `close_range(hw+1, ~0U)`; if `hw ≤ 2`
  (cannot occur for the error pipe as constructed, but the code must
  not underflow) a single `close_range(3, ~0U)` is correct because
  the handshake then sits inside the preserved stdio range.
- **Failure reporting:** a new handshake stage `STAGE_CLOSE_FDS`
  (next free value, 8) reported through the existing
  `write_child_error` and mapped to `SpawnFailed` with a
  descriptor-closure reason — distinct from exec, signal, dup and
  chdir stages, per the plan's contract item 4. The handshake is
  still open at that point by construction, so the report always has
  its channel.
- **Fallback (kernel < 5.9 / `ENOSYS`):** a bounded `close()` loop
  over the same two ranges with the ceiling read by the **parent**
  before fork from the **hard** `RLIMIT_NOFILE` and passed into
  `exec_child` as a plain integer (`getrlimit` is not on the POSIX
  async-signal-safe list, so the child must not call it; the parent
  already performs pre-fork limit reads for its stack aggregate).
  The hard limit is a kernel-enforced ceiling on descriptor numbers,
  so the loop covers the above-soft-limit case (HZ-F2). Named
  residual: descriptors surviving a *privileged lowering of the hard
  limit after they were opened* — no gev code path or plausible host
  does this; recorded, not engineered around. Whether H3b ships the
  fallback or instead refuses on `ENOSYS` is a review decision; the
  fallback is ~10 lines and is recommended.
- **musl:** the `close_range` wrapper's availability in the pinned
  libc for the musl target must be confirmed at H3b (the syscall
  exists; musl remains unclaimed programme-wide regardless).

### 4.2 macOS — CLOEXEC-marking sweep with a kernel-cap bound

Settled platform facts: macOS has **no** `pipe2`, **no** `close_range`,
**no** `closefrom`, and **no** `F_CLOSEM` fcntl command [doc: Python
fcntl documentation exposes `F_CLOSEM` on NetBSD and AIX only; the
sudo/OpenSSH `closefrom` implementations use it only where autoconf
detects it and fall back to a loop on macOS] [src: the pinned libc
0.2.191 exposes `F_CLOSEM` only for AIX and NetBSD targets, nothing
for Apple]. The available in-child primitive is therefore a sweep:

- **Form:** for `fd` in `[3, bound)`: `fcntl(fd, F_SETFD, FD_CLOEXEC)`.
  Marking rather than closing is deliberate: it is idempotent for the
  executor's own already-CLOEXEC descriptors (including the handshake
  writer, which needs no exclusion), cannot close a descriptor setup
  still needs, and reaches the identical post-exec state — at
  `execve` every marked descriptor closes atomically. If `execve`
  fails, the child reports through the handshake and `_exit`s, so no
  marked descriptor outlives the child either way. `fcntl` is on the
  POSIX async-signal-safe list. Individual `EBADF` results are
  expected (most numbers are unopen) and are not failures; the sweep
  has no partial-failure mode to report, which is acceptable because
  its bound is a kernel cap (below), not an estimate.
- **Bound:** `bound = min(hard RLIMIT_NOFILE if finite, kern.maxfilesperproc)`,
  computed once by the parent (sysctl read is parent-side; cached)
  and passed into `exec_child` as an integer. `kern.maxfilesperproc`
  is the kernel's per-process descriptor ceiling — descriptors cannot
  exist at or above it regardless of rlimits, which is what makes the
  sweep complete rather than heuristic. The soft limit is explicitly
  rejected as a bound (HZ-F2; on modern macOS the soft limit is also
  observed as high as 1048576 [doc: third-party measurement in the
  agent-bridle fdguard documentation], which would make the sweep
  cost ~0.6 s by the §3 analogue; at the typical
  `maxfilesperproc` of 61440 [doc: same source] the analogue cost is
  ~37 ms per exec — real, bounded, and paid only on macOS).
- **`POSIX_SPAWN_CLOEXEC_DEFAULT`** exists on macOS (10.15+) [doc:
  Apple `spawn.h`; Swift Subprocess's published platform table] and
  closes, kernel-side, every descriptor not named by a file action.
  It is the better primitive *where `posix_spawn` is the mechanism* —
  noted as an optional hardening for the extensions path at its own
  gate — but it cannot serve the executor, whose accepted engine is
  `fork`/`execve`; adopting it there would replace the acquisition
  engine, which the plan forbids.

### 4.3 Reverse inheritance — platform split

- **Linux:** nothing to add. Atomic creation is complete (§1.2
  HZ-R2); no gate, no mutex change.
- **macOS:** a host-wide launch gate **is** required as the standing
  mechanism for any process where a stranger spawn can be concurrent
  with a dispatch — specified in §5.3. For the embedded CLI as
  audited (§2), no such concurrency exists today; the gate wiring
  recommended in §5.3 makes that safety a mechanism instead of a
  scheduling fact.

## 5. Exact proposed production files and change boundaries (H3b)

### 5.1 `ai/src/exec/unix.rs` — child closure (the substantive change)

- `exec_child`: insert the closure step after `chdir`, before
  `execve`, per §4.1/§4.2 (Linux `close_range` two-range + fallback;
  macOS marking sweep). New stage constant `STAGE_CLOSE_FDS` and its
  decode string beside the existing ones (`:209–215`, `:1248`).
- Parent: compute the closure bound(s) before fork (hard-limit read;
  macOS sysctl cached in a `OnceLock`) and pass as plain integers —
  `exec_child` gains parameter(s), no new syscalls in the child
  beyond the closure primitives themselves.
- Nothing else in the file changes: reservation, fork placement,
  `setsid`/process-group ownership, signal reset, handshake,
  publication, supervision, cleanup and reaping are untouched, as the
  plan requires.

### 5.2 No other executor files

`custody.rs`, `unix_shell.rs`, `exec/mod.rs` contracts, and all
Windows files: unchanged. No new dependency (pinned libc already
exposes everything used). No generic Unix launcher.

### 5.3 The macOS host gate — `ai/src/spawn_gate.rs` (new, small)

Promote the executor's macOS serialisation into one gev-ai-wide gate
so every first-party spawn in an executor-hosting process can
participate (dependency direction: gev-cli already depends on
gev-ai; the editor links it too):

- **Mechanism:** `pub fn acquire() -> SpawnGateGuard` over a static
  `Mutex<()>`. Real only on non-atomic Unix (macOS); a zero-cost
  no-op on Linux/Android (atomic creation) and Windows (different
  mechanism, H1). Poison-tolerant lock (`into_inner` on poison, the
  codebase's established pattern); the guard is RAII, so a panic
  unwinds through it and releases — a panicking participant can
  poison but never wedge the gate.
- **Participants and exact boundaries:**
  - Executor (macOS): replaces `SPAWN_SERIAL` 1:1 — acquired before
    `SpawnPipes::new`, released after the fork and the parent's
    closing of the child ends (today's span, `:424–494`, unchanged).
  - Extension dispatch (`cli/src/extensions.rs`, Unix `posix_spawn`
    fn): acquired immediately before `libc::posix_spawn`, released
    immediately after it returns.
  - rrg outline (`cli/src/document.rs`, non-Windows spawn fn):
    acquired immediately before `Command::spawn`/`output()`,
    released immediately after the spawn call returns (for
    `output()`: the call includes the wait — see the boundary rule
    below; the rrg call should be restructured to `spawn()` + release
    + wait, or the gate is held across a bounded, fast, local child;
    H3b must pick the spawn-then-release form to keep the rule
    uniform).
- **Why it is never held across execution or waits:** the gate
  protects a *creation window* (descriptor creation → CLOEXEC), not
  an execution. Holding it across a wait would serialise every host
  launch behind the longest child, and would deadlock against any
  child that itself launches a gev route needing the gate. Release
  happens at the first moment the participant's descriptors are
  CLOEXEC or its child has exec'd — both are spawn-call boundaries,
  never wait boundaries.
- **Failure behaviour:** a failed spawn releases the guard (RAII) and
  propagates its original error unchanged; the gate adds no error
  class of its own.
- **Deferred participants (recorded requirements, not H3b code):**
  daemon serve process (`daemon.rs` start + `ps` spawns) adopts the
  gate at the daemon host gate; editor git spawns (`tui/src/repo.rs`)
  adopt it at the editor host gate. An unmanaged dependency spawn
  inside any host process voids the gate for that host (plan D9) —
  the gate is a mechanism for audited participants, not a claim
  about unaudited code.

## 6. Closure bound and async-signal-safety reasoning

- Between `fork` and `execve` the child may only use
  async-signal-safe operations on pre-fork memory. The design adds:
  `close_range` (bare syscall), `close` and `fcntl(F_SETFD)` (both
  on the POSIX async-signal-safe list). No allocation, no directory
  enumeration (`/proc`/`/dev/fd` reads are parent/probe-side only),
  no locks (the child never touches the gate mutex), no `getrlimit`
  or `sysctl` in the child (bounds are parent-computed integers).
- Bounds are kernel ceilings, not estimates: Linux `close_range`
  needs no bound at all (`~0U`); the fallback loop and the macOS
  sweep are bounded by the hard descriptor ceiling /
  `kern.maxfilesperproc`, above which descriptors cannot exist.
  Work is therefore finite and known before the fork: worst case one
  syscall (Linux primary) or ~61k `fcntl` calls (macOS at the typical
  cap; §3 analogue ~37 ms).
- The handshake contract is preserved exactly: the writer stays open
  and unmarked-changes nothing (Linux: excluded by range; macOS:
  already CLOEXEC, marking is a no-op on it) until `execve` closes it
  via its own CLOEXEC flag; a closure failure on Linux is reported
  through it under a distinct stage before any exec is attempted.

## 7. Required macOS verification and unresolved questions

None of the following can be discharged from Linux, cross-compilation
or documentation. All are H3b entry conditions for the macOS host:

- **M1 — Primitive absence, on-device:** confirm `close_range`,
  `closefrom`, `F_CLOSEM` and `pipe2` are unavailable on the target
  macOS versions (compile/link probe), settling §4.2's premise
  natively rather than by documentation.
- **M2 — Bound values and sweep cost, on-device:** read
  `kern.maxfilesperproc` and `RLIMIT_NOFILE` soft/hard in a stock
  macOS CLI process; measure the marking sweep at that bound in the
  fork child (budget: it must remain small against a ≥ 100 ms
  command; if the measured cost is unacceptable, H3b stops and the
  bound strategy is re-reviewed).
- **M3 — Race reproduction and closure, on-device:** reproduce HZ-R1
  with the production creation pattern (executor pipes vs a stranger
  spawn), then show the gate (§5.3) closes it: stranger execs during
  dispatches capture nothing, EOF is not delayed.
- **M4 — Post-exec inventory, on-device:** sentinel descriptors
  (a) without CLOEXEC, (b) at a high number near the cap, (c) opened
  before a soft-limit lowering — after the sweep and exec, the child
  holds only fds 0, 1, 2.
- **M5 — Handshake integrity, on-device:** forced stage failures
  around the closure step still report the correct stage; the closure
  step never closes or prematurely marks anything that changes EOF
  semantics.
- **M6 — `POSIX_SPAWN_CLOEXEC_DEFAULT`, on-device (optional):** if
  the extensions path is later hardened with it, verify file-action
  behaviour for the stdio it must keep. Not required by this design.

**Unresolved questions for the review:** (i) Linux fallback —
ship the hard-limit loop, or refuse on `ENOSYS` (§4.1)? (ii) Gate
wiring scope — wire `document.rs`/`extensions.rs` in H3b as §5.3
recommends, or gate only the executor and record the CLI's
no-concurrency property as an audited invariant instead? (iii) The
macOS sweep's worst-case cost (M2) may argue for marking only up to
a parent-scanned high-water mark plus the kernel cap as a second
pass — rejected here as racy (a concurrent opener can exceed the
scan between scan and fork), but the review should confirm that
rejection knowingly.

## 8. H3b acceptance tests and stop conditions

**Acceptance tests (native, per platform):**

1. Child fd inventory after exec: only 0, 1, 2 — with sentinels of
   each kind in §7-M4 present before the fork (Linux: run today
   against the probe design; macOS: M4).
2. Handshake: forced closure failure (Linux: injected `close_range`
   error via test seam) reports `STAGE_CLOSE_FDS` → `SpawnFailed`,
   no process survives, custody `Complete`; success path EOF timing
   unchanged.
3. Reverse (macOS, M3): concurrent stranger spawns during repeated
   dispatches capture no executor descriptor; EOF never delayed by
   a stranger. Linux: the existing atomicity is regression-pinned by
   the `rev-race` probe shape as a test.
4. Gate: a panicking participant releases the gate (subsequent spawn
   proceeds); a failed spawn releases it; the gate is never held
   across a wait (test: a long-running child spawned under the gate
   does not block a second participant's spawn).
5. Regression: the full existing Unix supervision/custody/stdio/
   environment suites pass unchanged; no accepted stage's meaning
   changes (stages 1–7 untouched, 8 added).
6. High-descriptor case: a sentinel above a lowered soft limit is
   closed on both platforms (Linux `fwd-high` shape; macOS M4c).

**Stop conditions (from the plan §10, applied):** stop and report
rather than weaken a gate if the macOS bound cannot be established
as a kernel ceiling (M2), the sweep cost is unacceptable and no
bounded alternative survives review, closure failure cannot be
reported through the handshake, any accepted signal/ownership/
handshake/cleanup behaviour would change, or a reachable launch in
an enabled host cannot join the gate.

---

## Requirements checklist

- [x] Verify exact baseline revision e963971 on feat/se2-host-safety
- [x] H3a.1 audit: unix.rs, extensions.rs, document.rs, daemon.rs, repo.rs, dependency launches
- [x] H3a.2 forward inheritance: primitives, fallback, closure bound, above-lowered-limit case
- [x] H3a.3 reverse inheritance: Linux atomicity; macOS gate design if required
- [x] H3a.4 native Linux probes with positive controls, reproduction commands recorded
- [x] H3a.5 macOS feasibility: primitives labelled doc/source/hypothesis; H3b verification cases
- [x] Deliverable report with all 8 required sections
- [x] Archive record + report; commit and push research artifacts only; no production changes

## Original prompt

# SE2-H3a — Unix Descriptor Inheritance Feasibility

Repository: gev

Branch: `feat/se2-host-safety`

Required baseline:
`e96397132ea3d6acb160d607fd4fab1d132a524d`

H1 and H2 are accepted at the checkpoint level.

This assignment authorizes investigation and implementation planning only. Do not begin H3b.

## Required context

Read:

- MAP.md.
- Accepted revised SE2-H-IMPLEMENTATION-PLAN-PI.md, particularly H3.
- SE2-H-R1-WINDOWS-HOST-SAFETY-HANA.md, including its corrections.
- Accepted SE2 Unix executor implementation and specifications.
- Current Unix executor and relevant host subprocess launch paths.

Verify the exact baseline revision.

## Objective

Establish the smallest safe Unix descriptor inheritance strategy for the existing embedded CLI executor, covering Linux and macOS.

Distinguish forward inheritance from reverse inheritance.

Preserve the accepted executor architecture and lifecycle semantics.

## H3a.1 — Current implementation audit

Inspect:

- `ai/src/exec/unix.rs`
- `cli/src/extensions.rs`
- `cli/src/document.rs`
- `cli/src/daemon.rs`
- `tui/src/repo.rs`
- Relevant resolved dependency launch paths.

Identify:

- Descriptor creation and CLOEXEC ordering.
- Fork/exec and posix_spawn boundaries.
- Descriptors intentionally preserved through child setup.
- The exec-error handshake descriptor lifecycle.
- All subprocess launch paths reachable within the intended embedded CLI host.
- Deferred daemon/editor paths and their actual reachability boundaries.

Do not classify a launch path as safe merely because it belongs to a different module.

## H3a.2 — Forward inheritance

Determine how the executor child can close all unrelated inherited descriptors before exec.

Evaluate available platform primitives and the smallest defensible fallback.

Requirements:

- Preserve descriptors 0, 1, 2 and the required exec-error handshake writer during setup.
- After successful exec, only intended standard descriptors remain.
- Preserve async-signal safety between fork and exec.
- Avoid allocation, directory enumeration and unbounded work in the child.
- Preserve existing setup failure reporting.
- Address descriptors already open above a subsequently lowered descriptor limit.

Verify actual availability and semantics against the repository's supported platforms and pinned dependencies.

Do not assume that the current soft descriptor limit is a sufficient closure ceiling.

## H3a.3 — Reverse inheritance

Determine whether existing executor descriptor acquisition can race with unrelated subprocess creation.

For Linux, examine atomic CLOEXEC acquisition and remaining inheritance windows.

For macOS, examine pipe creation followed by fcntl and whether a host-wide launch gate or another supported primitive is required.

If recommending a launch gate, specify:

- Every reachable participant.
- Exact acquisition and release boundaries.
- Failure and panic behavior.
- Why it cannot be held across child execution or waits.
- Remaining unmanaged dependency risks.

Do not propose an executor-local mutex as sufficient protection against unrelated host subprocess launches.

## H3a.4 — Native Linux probes

Use bounded, reproducible native Linux experiments to establish:

- Forward inheritance of deliberately opened non-CLOEXEC descriptors.
- Correct preservation of intended standard descriptors and the handshake.
- Closure of a deliberately opened high-numbered descriptor.
- Reverse inheritance during concurrent descriptor acquisition and unrelated process launch.
- Positive controls demonstrating that the probes detect unsafe behavior.

Use scratch fixtures or temporary instrumentation. Do not modify production behavior.

Run from a native Linux filesystem.

## H3a.5 — macOS feasibility

Research the corresponding macOS primitives, platform restrictions and race conditions.

Prepare focused native macOS verification cases for H3b.

Clearly distinguish:

- Source-verified findings.
- Documented platform behavior.
- Native Linux observations.
- Unverified macOS hypotheses.

Do not claim native macOS verification from Linux, cross-compilation or documentation alone.

## Required deliverable

Produce a concise implementation-ready report containing:

1. Current descriptor lifecycle and identified hazards.
2. Host launch-site inventory and reachability.
3. Native Linux probe results and reproduction commands.
4. Recommended Linux and macOS primitives.
5. Exact proposed production files and change boundaries.
6. Descriptor closure bound and async-signal-safety reasoning.
7. Required macOS verification and unresolved questions.
8. H3b acceptance tests and stop conditions.

Recommend the smallest implementation that satisfies the accepted H3 safety requirements.

## Boundaries

- No permanent production changes.
- No generic Unix launcher framework.
- No executor lifecycle or custody redesign.
- No Windows changes.
- No resource-limit implementation.
- No H3b implementation.
- No full CI.
- No merge.

Archive the report and task record. Commit and push research artifacts only.

Report exact revisions, native evidence, platform limitations and elapsed time.

Stop awaiting design review.
