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

# Correction R1 — Closure Strategy Resolution (2026-12-21)

Appended under SE2-H3a-R1, starting from `dd57b9e`
(full: `dd57b9eaadda72b10e7a1196d8f97ffbde9d462d`, verified as both
the required starting revision and the worktree HEAD before this
correction). R1 supersedes: §4.1's fallback recommendation, §4.2's
bound claim, §5.3's rrg boundary option, §6's bound sentence, §7's
M2 and unresolved questions (i) and (iii). Everything else stands.
Evidence classes are labelled [src] source inspection, [doc]
documented behaviour, [lin] native Linux measurement, [mac?]
unresolved on macOS.

## R1.1 — Linux: the hard-limit fallback is defective; fail closed

- **The defect is real, and it is the soft-limit trap one level up.**
  Lowering a limit does not revoke descriptors already open above
  it. Measured on this VM [lin]: a process opened a file, duplicated
  it to fd 500, then lowered `RLIMIT_NOFILE` to (64, 64);
  `fstat(500)` still succeeded — fd 500 remained open and usable —
  while a loop bounded by 64 cannot reach it by construction.
  `close_range(3, ~0U)` then closed it. A hard-limit-bounded loop
  therefore misses exactly the descriptors HZ-F2 is about, whenever
  the hard limit was lowered after they were opened. §4.1's fallback
  is **withdrawn**, not merely unproven.
- **Policy: `close_range` only, failing closed.** Any nonzero return
  from the closure call (including `ENOSYS` on a pre-5.9 kernel) is
  reported through the handshake as `STAGE_CLOSE_FDS` →
  `SpawnFailed`, with the existing cleanup path and no surviving
  process — the same failure shape §4.1 already specified, now with
  no fallback behind it. This is the smallest defensible policy: one
  syscall, range-complete by construction, truthful failure.
- **Call form: raw syscall, not the glibc wrapper.** Invoke
  `libc::syscall(libc::SYS_close_range, …)`. The pinned libc 0.2.191
  exposes the `close_range` wrapper only for linux-gnu [src:
  `linux/gnu/mod.rs:1214`; no musl entry], and the wrapper also
  couples the binary to glibc ≥ 2.34's symbol. The syscall form
  removes both couplings; the kernel (≥ 5.9) is the only floor.
- **Compatibility consequence, stated not buried.** No documented
  minimum Linux kernel version exists anywhere in the repo
  (searched: README, `docs/`, `MAP.md`, `docs/ENGINEERING.md` —
  none states one), so fail-closed `close_range` conflicts with no
  written commitment. It does create a *feature-scoped* floor: on a
  pre-5.9 kernel the shell executor refuses with `SpawnFailed`
  while the rest of gev is unaffected. H3b's task record and release
  notes must state this explicitly for owner visibility; it must
  not ship as a silent behaviour change. (CI's hosted Linux runners
  are ≥ 5.15 as observed, which is an observation, not a
  commitment.)

## R1.2 — macOS shared launch gate: final boundaries

The gate (§5.3) is selected over reliance on CLI sequencing. It is a
static `Mutex<()>` in gev-ai, real only on non-atomic Unix, acquired
through a poison-tolerant RAII guard (`into_inner` on poison — the
guarded state is `()`, so poisoning carries no corrupt invariant).
Final spans, covering every non-atomic creation/duplication path in
each participant:

- **Executor** (macOS): acquire **before** `SpawnPipes::new` (the
  three `pipe()`+`fcntl` pairs are the window; `lift_fd`'s
  `F_DUPFD_CLOEXEC` is atomic and needs no cover, but sits inside
  the span anyway). Hold across creation, lift and `fork()`. The
  child branch never releases (it proceeds to `execve` or the error
  `_exit`; releasing its copy would be meaningless and it must not
  try). The parent releases **after** it has closed its copies of
  the child ends post-fork — i.e. today's `SPAWN_SERIAL` span
  (`unix.rs:424–494`) unchanged — which is before handshake reading
  and supervision begin.
- **Extension dispatch** (`cli/src/extensions.rs`, Unix path):
  acquire immediately before the `libc::posix_spawn` call, release
  immediately after it returns. `posix_spawn` is synchronous (the
  child exists and has exec'd, or the call has failed, at return),
  so this span covers the spawn's internal fork without covering
  anything after it. Any waiting for the extension's exit or output
  happens after release, outside the guard's scope.
- **rrg outline** (`cli/src/document.rs`, non-Windows path):
  `Command::output()` is **not** an acceptable gated form — it holds
  the call across the child's execution and concurrent draining.
  The gated form is mandatory: acquire, `Command::spawn()`, release
  immediately on return, then `wait_with_output()` after release.
  The span must cover the whole `spawn()` call because std's
  internal pipe creation for captured stdout/stderr is itself a
  non-atomic create-then-CLOEXEC sequence on macOS and is invisible
  to gev; the gate is the only mechanism that serialises it against
  an executor dispatch.
- **Never held across:** child execution, `wait`/`waitpid`,
  `wait_with_output` or any output draining, handshake reads,
  supervision, cleanup or reaping — for every participant, without
  exception. The gate serialises creation windows only.
- **Failure and panic:** a failed spawn releases the guard by RAII
  scope exit and propagates its original error/return code
  unchanged; the gate adds no error class. A panic while holding the
  guard unwinds through it (release) and poisons the mutex; the next
  acquirer proceeds via `into_inner`. A fork failure in the executor
  span behaves identically (RAII release on return path).
- **Deferred participation (binding, not H3b code):** before the
  daemon host may enable an executor, its serve process adopts the
  same gate around the `daemon.rs` self-start `Command` spawn and
  the macOS `ps` `Command` spawn; before the editor host may, the
  `tui/src/repo.rs` git `Command` spawns (worker threads — the one
  genuinely concurrent case found in the audit) adopt it. An
  unmanaged or dependency-internal spawn in any host voids the gate
  claim for that host (plan D9).

## R1.3 — macOS closure bound: `kern.maxfilesperproc` is not proven; design is conditional

- **Correction.** §4.2/§6 claimed descriptors "cannot exist at or
  above" `kern.maxfilesperproc`. That treats an *allocation cap* as
  an *inventory bound*, and it is not established. The sysctl caps
  new descriptor allocation per process [doc: Apple `sysctl` /
  kernel behaviour] and is writable by root at runtime; per the
  R1.1 mechanism [lin for the class], lowering a cap does not revoke
  descriptors already open above it. Whether Darwin preserves an
  already-open descriptor across a lowering of
  `kern.maxfilesperproc` or of the hard `RLIMIT_NOFILE` is
  **[mac?] — not resolvable from Linux.** The unconditional bound
  claim is withdrawn.
- **Interim bound (conditional design).** Until the native
  experiment below resolves it, the sweep bound is
  `B = max(kern.maxfilesperproc at dispatch, hard RLIMIT_NOFILE if
  finite, parent's enumerated highest open fd at dispatch)`
  (enumeration via `proc_pidinfo(PROC_PIDLISTFDS)` in the parent,
  where allocation is legal). B covers every descriptor allocated
  under caps in force at its creation, except one opened above a
  cap that a privileged actor (root sysctl) or the process itself
  (hard-limit lowering — gev never does this) lowered afterwards.
  That residual is named here, not engineered around and not
  silently accepted: plan D3 makes H3 safety non-waivable, so if the
  experiment shows the residual is real on macOS, the bound question
  returns to the review as a stop-condition item.
- **Primitives reconsidered.** `POSIX_SPAWN_CLOEXEC_DEFAULT`
  remains the only kernel-exact closure on Darwin (the kernel
  closes everything not named by a file action, at any number) —
  and remains unavailable to the executor, whose accepted engine is
  `fork`/`execve`. `getdtablesize()` reflects the soft limit and is
  rejected (HZ-F2). In-child enumeration (`/dev/fd`) stays rejected:
  allocation and directory reads are not async-signal-safe. No new
  primitive changes the conclusion; the marking sweep stands, with
  its bound conditional.
- **Sweep specification (final).** In `exec_child`, after `chdir`,
  before `execve`: for `fd` in `[3, B)`,
  `fcntl(fd, F_SETFD, FD_CLOEXEC)`. Coverage: every open descriptor
  in `[3, B)` is CLOEXEC after the sweep and therefore closed at
  `execve`; fds 0/1/2 are untouched; the handshake writer is already
  CLOEXEC, so marking it is a no-op and it stays usable for failure
  reporting until `execve` closes it — handshake preservation is by
  construction, as on Linux. Async-signal safety: `fcntl` is on the
  POSIX async-signal-safe list; the loop uses only pre-fork stack
  integers (B is parent-computed and passed in); no allocation,
  locks, `getrlimit` or `sysctl` in the child. Failure handling:
  `EBADF` (number not open — the expected common case) is ignored;
  `EINTR` retries the same fd; **any other error fails the sweep**:
  the child reports `STAGE_CLOSE_FDS` through the handshake and does
  not exec — superseding §4.2's "no partial-failure mode", the sweep
  now fails closed exactly like Linux. Worst-case work: `B − 3`
  `fcntl` calls, known before the fork; at the documented typical
  `maxfilesperproc` of 61440 that is ≤ 61,437 calls (Linux analogue
  ~37 ms [lin], not macOS evidence).
- **Native measurement procedure (replaces M2, becomes M2′).** On a
  native macOS host, in a scratch fixture: (1) record
  `kern.maxfilesperproc`, soft/hard `RLIMIT_NOFILE`, and compute B;
  (2) time the sweep in the fork child over `[3, B)` for 100
  iterations with an empty table and with ~5,000 descriptors open;
  report median and p95 — acceptance budget: small against a 100 ms
  command, else stop and re-review; (3) the bound experiment: open a
  sentinel above 64, lower the hard limit to 64 unprivileged, check
  the sentinel survives and which candidate bounds miss it; then,
  with root, lower `kern.maxfilesperproc` below an open sentinel and
  check survival and whether new opens are capped. Restore the
  sysctl afterwards. The H3b macOS design is **conditional on (3)**:
  if existing descriptors survive cap-lowering, B must additionally
  include a process-start snapshot of `kern.maxfilesperproc` taken
  at executor construction, and the privileged-lowering residual
  goes to the review explicitly.

## R1.4 — Extension forward inheritance: separate defect, gate now, closure later

- **Classification.** HZ-R3 conflated two directions; separated:
  (a) the extension spawn as a *stranger* that can capture executor
  descriptors on macOS — that is the executor's **reverse**
  inheritance hazard (HZ-R1), and it **is** in H3b scope, closed by
  the gate participation finalised in R1.2. (b) The extension child
  *receiving* the host's non-CLOEXEC descriptors because
  `posix_spawn` was called with NULL attributes — that is **general
  forward inheritance into a non-executor child**. The victim and
  the control differ: no executor exists in the extension route's
  process invocation, no executor descriptor is at risk, and the
  fix is spawn attributes at that call site, not child closure.
- **Determination.** The accepted H3 contract (plan §5, items 1–4)
  governs the executor child's descriptor set; it requires (a) now
  and does not require (b) now. Correcting (b) inside H3b would
  expand H3 into per-callsite Unix spawn redesign, which the brief
  forbids. (b) is therefore recorded as a distinct follow-up item
  for the extension route, with its designated minimal mechanism
  already identified: `POSIX_SPAWN_CLOEXEC_DEFAULT` plus explicit
  file actions for the stdio the extension child must keep [doc:
  macOS 10.15+], verified natively when that item is taken. If the
  review instead reads plan §5's "every affected launched child" as
  covering extensions, that change is one spawn-attribute block in
  `extensions.rs` and can be added to H3b without any launcher
  redesign — but as scoped and reasoned here, it is not in H3b.

## Final proposed H3b strategy (post-R1)

1. **Linux:** in `exec_child` after `chdir`, before `execve`:
   two-range `close_range` via raw `syscall(SYS_close_range)`
   preserving the handshake writer; any failure →
   `STAGE_CLOSE_FDS` → `SpawnFailed`. No fallback loop.
2. **macOS:** the R1.3 marking sweep over `[3, B)`, failing closed
   on any non-`EBADF`/`EINTR` error via the same stage; B as
   specified, conditional on M2′(3).
3. **macOS gate:** `ai/src/spawn_gate.rs` with the exact R1.2 spans
   for executor, extensions and document (document restructured to
   spawn-then-release; semantics of `output()` preserved via
   `wait_with_output` after release). Linux: no gate, no change to
   atomic creation.
4. **Nothing else:** no other production files, no new dependency,
   no launcher, no lifecycle or custody change. Extension forward
   inheritance (R1.4b) is a separate recorded item, not H3b.

**Remaining macOS-native prerequisites:** M1 (primitive absence),
M2′ (bound experiment + sweep timing, above), M3 (gate race
reproduction/closure), M4 (post-exec inventory incl. sentinel above
a lowered soft limit), M5 (handshake integrity around the closure
stage). M6 unchanged (optional, extensions follow-up only).

**Exact acceptance tests (H3b):** §8 items 1–6 stand, amended:
item 2's injected-failure case now also covers `ENOSYS` (pre-5.9
simulation → `SpawnFailed`, no process) and the macOS sweep's
non-`EBADF` failure; item 4 gains the document-path case (a gated
rrg spawn releases before its child finishes — a second participant
spawns while rrg still runs); item 6's macOS form is M2′(3)/M4.
New item 7: Linux regression — a descriptor opened above a
subsequently lowered **hard** limit is closed by the executor child
(the R1.1 probe shape as a test).

- R1 checklist: [x] R1.1 fallback defect proven [lin], fail-closed
  policy and compatibility consequence stated; [x] R1.2 gate spans,
  failure/panic behaviour and deferred participation finalised;
  [x] R1.3 bound claim corrected, sweep specified, design marked
  conditional on M2′; [x] R1.4 directions separated, scope
  determined. No production changes; no CI.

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

## Follow-up prompt (SE2-H3a-R1, 2026-12-21)

# SE2-H3a-R1 — Unix Closure Strategy Resolution

Repository: gev

Branch: `feat/se2-host-safety`

Required starting revision: full committed SHA corresponding to `dd57b9e`. Verify the exact revision.

H3a research and native Linux evidence are accepted. Three implementation decisions and one scope clarification remain.

Read the accepted H3 plan, existing H3a report and archived probes.

## R1.1 — Linux fallback

The proposed hard-limit closure loop is not accepted without proof that it covers descriptors already open above a subsequently lowered hard limit.

Determine:

- Whether the hard-limit fallback has this defect.
- Whether requiring close_range conflicts with gev's documented Linux compatibility commitments.
- Whether failing closed through STAGE_CLOSE_FDS and SpawnFailed is the smallest defensible policy.

Prefer close_range with explicit failure reporting over an unproven fallback.

Do not silently raise the supported minimum kernel version.

## R1.2 — macOS shared launch gate

The shared host launch gate is selected over reliance on current CLI sequencing.

Finalize the exact acquisition and release boundaries for:

- Executor descriptor creation and fork.
- CLI extension posix_spawn.
- CLI document/rrg subprocess creation.

Account for all non-atomic descriptor creation and duplication paths.

Verify that no gate is held across child execution, waiting, output draining or cleanup.

Specify failure and panic behavior and the deferred daemon/editor participation requirements.

## R1.3 — macOS closure bound

Establish whether kern.maxfilesperproc is a defensible upper bound covering every descriptor already open in the process, including after relevant limits or system settings are lowered.

Do not treat an allocation limit as an existing descriptor inventory without evidence.

Reconsider available platform-specific primitives if necessary.

For the proposed CLOEXEC marking sweep, specify:

- Exact closure coverage.
- Async-signal-safety reasoning.
- Handling of EBADF and other fcntl failures.
- Handshake preservation.
- Worst-case syscall count.
- Native macOS performance measurement procedure.

If Linux-hosted research cannot resolve the bound, provide a focused native macOS experiment and mark the design conditional on its result.

## R1.4 — Extension forward inheritance

Classify the discovered posix_spawn NULL-attributes inheritance behavior.

Distinguish the executor's reverse inheritance hazard from general extension forward inheritance.

Determine whether the accepted H3 safety contract requires correcting both now.

Do not expand H3 into a generic Unix launcher redesign.

## Deliverable

Append a concise correction to the existing H3a report.

Provide the final proposed H3b strategy, remaining macOS-native prerequisites and exact acceptance tests.

Distinguish documented behavior, source inspection, native Linux evidence and unresolved macOS behavior.

No production changes, no H3b implementation, no full CI.

Active investigation budget: 5–10 minutes, excluding native verification.

Archive, commit and push the research correction. Stop awaiting review.
