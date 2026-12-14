# PG6 — Daemon process lifecycle management

Agent: Ether
Started: 2026-12-13T21:46:08+08:00
Completed: 2026-12-13T22:09:55+08:00

## Report

- Outcome: done — ACCEPTED by Jojo 2026-12-14 and
  closed/archived (see the Closure section at the
  end of this file)
- What changed: PG5 closed and archived (accepted,
  E1/E2 and D1'–D6' preserved); the roadmap now
  defers gevh until gevh is ready and continues
  daemon development one milestone at a time; PG6
  adds daemon process lifecycle management —
  `gev daemon start|stop|restart|status|logs` over
  the existing daemon, with (pid, instance, config
  root) metadata, control-endpoint status/shutdown,
  and platform detachment — protocol stays v7.
- How: contracts L1–L8 were established before
  production changes; `daemon start` spawns the same
  binary with `--serve-ai` (Unix setsid, Windows
  DETACHED_PROCESS), stdio appended to the config
  root's `daemon.log`, and returns only after the
  control endpoint answers status with the instance
  the child wrote to `daemon.json`; shutdown refuses
  while an execution is active and otherwise discards
  retained state explicitly, by count, draining each
  retained session exactly once.
- Left over: Windows and macOS behavior rests on the
  CI run submitted at close-out (the local Windows
  target check cannot run here — the `ring` build
  script needs a Windows toolchain — so the Windows
  detachment/metadata code is verified by CI, not
  locally). No PG7 or other milestone was begun.
- Binary size: release `gev` 13,574,328 → 13,650,768
  bytes (+76,440, +0.6%), Linux x86-64, measured
  before the first edit and at the final head.

Status: awaiting Jo's acceptance (E1 verdict: not-yet)
Branch: cli-daemon-g1

## Prompt (Jojo, 2026-12-13, verbatim)

> PG5 is accepted. Close and archive the task through Flowork, preserving E1, E2, all corrective contracts, verification evidence and remaining non-blocking findings.
>
> Update the roadmap: gevh integration is deferred until gevh is ready. Continue daemon development independently, one milestone at a time.
>
> # PG6 — Daemon process lifecycle management
>
> ## Objective
>
> Turn the current foreground daemon into a manageable background process that users can operate without dedicating a terminal to it.
>
> ## CLI surface
>
> - `gev daemon start` — launch the daemon in the background and return after confirmed readiness.
> - `gev daemon stop` — gracefully shut down the daemon.
> - `gev daemon restart` — gracefully stop and start again, inheriting the invoking environment.
> - `gev daemon status` — report whether the daemon is running.
> - `gev daemon logs` — display daemon operational diagnostics.
> - `gev --serve-ai` — preserve the existing foreground mode for development and debugging.
>
> ## Requirements
>
> ### 1. Background process ownership
>
> - The daemon survives closure of its launching terminal.
> - Support native Windows, Linux and macOS.
> - Reuse the existing daemon implementation rather than introducing a second runtime.
> - Do not require administrator privileges, Windows Services, systemd or launchd registration.
> - Prevent duplicate daemons under the same configuration root.
> - Confirm actual endpoint readiness before reporting successful startup.
> - Handle startup failures and stale process metadata honestly.
>
> ### 2. Lifecycle management
>
> - Establish reliable process identification without relying on PID alone.
> - Stop and restart must target only the daemon belonging to the selected configuration root.
> - Define graceful shutdown behavior for active executions, retained sessions and uncollected results.
> - Never silently terminate active execution or discard retained state.
> - Preserve exactly-once log termination during orderly shutdown.
> - Establish bounded startup and shutdown behavior.
>
> ### 3. Runtime status
>
> Provide a minimal operational status containing:
>
> - Running or stopped state.
> - Process ID.
> - Uptime.
> - Protocol version.
> - Configuration root.
> - Whether execution is currently active.
>
> Status must remain accessible while the execution permit is occupied.
>
> Do not implement detailed session or execution listings yet.
>
> ### 4. Operational logging
>
> Define where background daemon stdout/stderr and startup diagnostics are written.
>
> Keep operational diagnostics separate from existing AI session logs. Ensure background execution cannot block because its output is attached to an abandoned terminal or an unread pipe.
>
> ### 5. Preservation
>
> - Embedded execution remains the default.
> - Daemon startup remains explicit.
> - Preserve PG1–PG5 behavior and protocol guarantees.
> - Preserve foreground daemon operation.
> - Preserve runtime-owned proxy and configuration resolution.
> - No automatic startup, concurrent scheduling, persistent disk-backed sessions or gevh integration.
>
> ## Development procedure
>
> Inspect the existing daemon startup, endpoint locking, process ownership and platform-specific IPC implementations first.
>
> Establish the process lifecycle, readiness, shutdown, metadata and diagnostic contracts before production changes.
>
> Investigate platform-specific process detachment where necessary, particularly Windows terminal closure behavior. Prefer existing dependencies and minimal platform-specific code.
>
> Verify actual terminal-independent operation, duplicate-start prevention, stale metadata handling, startup failure, stop/restart behavior and lifecycle management while an execution is active.
>
> Record implementation locations and verification evidence for every acceptance criterion.
>
> Run local verification, submit remote CI without waiting, and stop at awaiting-evaluation.
>
> PG6 only. Do not begin PG7 or other future milestones.

## Roadmap update (recorded with this task)

PG1–PG5 are accepted and archived. gevh integration
is deferred until gevh is ready — it is not a
dependency of, or a blocker for, daemon development.
Daemon development continues independently, one
milestone at a time: PG6 is the current milestone,
and no later milestone is begun by this task.

## PG5 closure

Complete at `63acee4`: the PG5 task is archived at
`tasks/archive/2026-12-13-pg5-detached-execution.md`
with E1 and E2 preserved in full, the corrective
contracts D1'–D6', all verification evidence, and
the remaining non-blocking findings recorded in its
Closure section.

## Inspection (before contracts)

- Daemon entry: `daemon::serve()` in
  `cli/src/daemon.rs`, reached from `gev --serve-ai`
  in `cli/src/main.rs`. It binds the ask endpoint,
  spawns the control-endpoint thread (listener bound
  inside its own thread because the Windows listener
  is not `Send`), prints `gev: AI daemon ready`, then
  accepts forever. There is no signal handling, no
  shutdown path, no process metadata, and no status
  operation; a killed daemon is the only way it ends.
- Endpoint ownership / duplicate prevention already
  exists per config root: on Unix the endpoint key is
  `sha256(config root)[..24]`, the socket lives under
  a private per-user runtime dir, and binding takes
  an exclusive file lock (`ALREADY_RUNNING` on
  contention); on Windows the named pipe is created
  with `FILE_FLAG_FIRST_PIPE_INSTANCE` under a
  logon-SID-scoped name with the same refusal. The
  control endpoint uses a distinctly derived key from
  the same root. PG6 reuses both, it does not add a
  second locking scheme.
- The execution permit is a shared `AtomicBool`
  (`busy`): set on accept, cleared by `Permit`'s
  drop. Control connections are never Busy-gated,
  which is what makes status-during-execution
  possible through the control endpoint.
- Retained sessions (PG4 store) and detached
  executions (PG5 registry) are in-memory `Arc`
  structures owned by `serve()`'s frame; dropping
  them ends sessions (each logger's drop writes
  `session_end`, exactly once per session because a
  session lives in exactly one place at a time).
- Platform IPC: `cli/src/daemon/unix.rs` (Unix
  sockets, peer-uid check) and
  `cli/src/daemon/windows.rs` (named pipes, logon-SID
  check, timeouts stored on the handle wrapper).
  Neither has a process-spawn/detach helper; process
  creation elsewhere in the CLI uses `std::process::
  Command`. `libc` is already a Unix dependency of
  gev-cli and `windows-sys` (with
  `Win32_System_Threading`) is already the Windows
  dependency — detachment needs no new crate.

## Contracts (established before production changes)

### L1 — Identity and metadata

The daemon writes a metadata file `daemon.json` in
its configuration root, atomically (temp file +
rename), only after both endpoints are bound and
before it announces readiness. It records: `pid`,
`instance` (a freshly minted daemon-instance id,
from gev-ai's session-id generator), `started_unix`
(seconds since the Unix epoch at startup), the
protocol `version`, and the `config_root`. Process
identification is the tuple (pid, instance,
config_root): a pid alone is never trusted. A client
verifies a running daemon by asking the control
endpoint for status and comparing the returned
instance id and pid with the metadata; a mismatch,
an unresponsive endpoint, or a dead pid means the
metadata is STALE — reported as stopped/stale, never
as running, and the stale file is removed by the
status/stop/start path that detects it (a live
daemon's file is never removed by another process:
removal happens only when no daemon answers for
that root, or by the daemon itself at shutdown).
Startup in a root whose metadata names a still-live,
answering daemon is a duplicate (L3).

### L2 — Background ownership and detachment

`gev daemon start` spawns the SAME binary with the
single argument `--serve-ai` (the existing daemon —
no second runtime), with stdin from null and
stdout/stderr appended to the operational log (L5),
inheriting the invoking process's environment
exactly (config root, proxy, TTL overrides all flow
through the environment, as foreground operation
already assumes). Detachment is platform-native and
minimal:

- Unix (Linux/macOS): the child calls `setsid()` in
  a `pre_exec` hook (`libc`, already a dependency),
  so it leads a new session with no controlling
  terminal and survives the launching terminal's
  closure and SIGHUP.
- Windows: the child is created with
  `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`
  creation flags (`std::os::windows::process::
  CommandExt`, no new dependency), so it has no
  console to lose when the launching console closes.

No administrator rights, service registration,
systemd, or launchd are involved anywhere.

### L3 — Readiness, duplicates, startup failure

`daemon start` returns only after confirmed
readiness: it polls the control endpoint's status
operation (bounded, 10 s) until the daemon answers
with the instance id the child wrote to the
metadata, and checks the child has not exited. If a
daemon for the same root already answers, start
refuses as a duplicate (exit 1) and spawns nothing —
endpoint binding (existing per-root lock / first
pipe instance) remains the ultimate guard if two
starts race. If the child exits before readiness or
the bound expires, start reports the failure, shows
the tail of the operational log as the startup
diagnostic, removes metadata only if it is stale
under L1, and exits 1 — it never reports success for
a daemon that did not answer.

### L4 — Status

Status is a control-endpoint operation
(`{ "version": 7, "daemon_status": true }`, answered
`{ "status": { … } }`), so it works while the
execution permit is occupied. The reply carries:
`running: true`, `pid`, `instance`, `uptime_secs`
(daemon-measured from its own start instant),
`version` (protocol), `config_root`, and
`busy` (whether an execution currently holds the
permit). The wire addition is additive on the
control endpoint only: no existing frame shape
changes, so the protocol version stays 7 and every
PG1–PG5 refusal story is unchanged; a pre-PG6 daemon
answers the new frame with its existing
`invalid AI daemon control request` error, which the
status client reports as an old daemon, not as a
crash. `gev daemon status` prints the fields when
the daemon answers (exit 0); when nothing answers it
prints the stopped state (exit 1), noting and
clearing stale metadata under L1. No session or
execution listings are provided.

### L5 — Operational logging

The background daemon's stdout and stderr go to
`daemon.log` in the configuration root, opened in
append mode by the starting process and handed to
the child as its stdout/stderr. That file holds
operational diagnostics only (readiness, shutdown,
daemon errors); AI session logs keep their existing
location and format (the gev-ai research logger,
selected by `--log` per ask) and are never written
to `daemon.log` by the daemon itself. Because the
child's streams are a regular file — never a pipe
and never a terminal — the daemon cannot block on
an abandoned terminal or an unread pipe.
`gev daemon logs` prints the file's current
contents to stdout (exit 1 with a plain message when
no log exists yet).

### L6 — Graceful shutdown

Shutdown is a control-endpoint operation
(`{ "version": 7, "daemon_shutdown": true }`). Its
behavior is defined for each kind of state:

- **Active execution:** if the permit is occupied,
  shutdown REFUSES with an explicit error naming the
  active execution; nothing is cancelled, terminated,
  or discarded. `gev daemon stop` reports the refusal
  and exits 1, and the daemon keeps running. (A user
  who wants the turn gone cancels it first — PG5's
  `--cancel-turn` for a detached turn, disconnect for
  a connection-bound one — then stops.)
- **Idle:** the daemon replies first, naming the
  counts it is about to discard — retained sessions
  and uncollected completed execution records — so
  discarding in-memory state on an explicit stop is
  never silent: the counts are in the stop reply on
  the daemon log line and in `gev daemon stop`'s own
  output. It then, on its own thread after the reply
  is written: drains the session store (each retained
  session drops exactly once, so each writes its
  `session_end` exactly once — L7), drops the
  execution registry, removes its metadata file,
  writes a shutdown line to its operational output,
  and exits 0.
- A second concurrent shutdown request is refused
  (shutdown is claimed exactly once by an atomic
  flag); shutdown of a stopped daemon is a plain
  `not running` error from the client, exit 1.

`gev daemon stop` is bounded (10 s): after the
daemon accepts shutdown it polls until the endpoint
stops answering and the pid is dead, then reports
stopped; on timeout it reports that honestly and
exits 1. `gev daemon restart` is stop (under the
same rules — a refusal stops the restart too) then
start, in the invoking environment; restart of a
stopped daemon is just a start. Foreground
`gev --serve-ai` keeps working exactly as before and
participates in the same status/shutdown/metadata
contracts (it is the same `serve()`).

### L7 — Exactly-once log termination

Orderly shutdown drains the retained-session store
by removing every entry from the map before
dropping it, so a session cannot be dropped twice;
hand-back, close, and expiry paths already remove
before dropping on their own paths, and the shutdown
drain runs only when no execution holds a session
out of the store (guaranteed by L6's active-execution
refusal). The daemon process then exits without
re-entering `serve()`, so no second drain exists.
A killed (not orderly) daemon keeps the pre-PG6
guarantee scope: `session_end` is not guaranteed.

### L8 — Preservation

Embedded execution stays the default; daemon use
stays explicit (`--backend daemon`, `--session`,
`--detach`, or `gev daemon start` followed by those).
Nothing auto-starts the daemon. PG1–PG5 wire
behavior, the freshness gate, runtime-owned config
and proxy resolution, and foreground operation are
unchanged apart from the daemon's new metadata write
and control operations. No concurrent scheduling, no
disk-backed sessions, no gevh integration.

## Requirements

- [x] `gev daemon start` launches the existing daemon
      in the background, detached per L2, and returns
      only after confirmed endpoint readiness (L3).
- [x] `gev daemon stop` gracefully shuts the daemon
      down under L6, bounded, targeting only the
      selected config root's daemon.
- [x] `gev daemon restart` stops (L6) and starts
      (L3) again, inheriting the invoking environment.
- [x] `gev daemon status` reports running/stopped,
      pid, uptime, protocol version, config root and
      busy state, and works while the permit is
      occupied (L4).
- [x] `gev daemon logs` displays the operational log
      (L5).
- [x] `gev --serve-ai` foreground mode preserved.
- [x] Duplicate daemons under one config root are
      prevented; different roots are independent.
- [x] Process identification uses (pid, instance,
      config root), never pid alone; stale metadata
      is handled honestly (L1).
- [x] Startup failures are reported with the
      operational-log diagnostic, never as success.
- [x] Active execution is never silently terminated
      and retained state is never silently discarded
      (L6); exactly-once `session_end` on orderly
      shutdown (L7).
- [x] Operational logging is separate from AI session
      logs and can never block the daemon (L5).
- [x] PG1–PG5 behavior and protocol guarantees
      preserved; embedded default; no auto-start, no
      concurrent scheduling, no disk-backed sessions,
      no gevh integration (L8).

## Plan

- [x] S1: This task record: prompt verbatim, roadmap
      update, inspection, contracts L1–L8. PG5 closure
      committed separately first. No production code.
- [x] S2: Daemon side: metadata (L1), status and
      shutdown control operations (L4/L6/L7), shared
      daemon state, protocol text, unit tests.
- [x] S3: Client side: `gev daemon start|stop|restart|
      status|logs` routing and implementation (L2/L3/
      L5), help line within the 20-line pin.
- [x] S4: Integration tests: start/status/stop,
      duplicate start, stale metadata, restart,
      status + stop-refusal while busy, shutdown with
      a retained session (exactly-once `session_end`),
      logs separation, foreground preservation.
- [x] S5: Full local verification, fixture-harness
      equivalence, MAP.md update, CI submission,
      close-out report; stop at awaiting-evaluation.

## Close-out (2026-12-13) — implemented, awaiting evaluation

Implementation: S2/S3/S4 at `61aa8b3` (daemon side,
client side, tests), Windows handle-import fix at
`1587e86`, MAP.md updated in the close-out commit.
All code is in `cli/src/daemon.rs` (lifecycle state,
metadata, status/shutdown operations, the
`gev daemon` client commands) plus routing and the
merged help line in `cli/src/main.rs`; the daemon's
protocol text in `daemon.rs` records the PG6
contracts beside PG1–PG5.

### Evidence per acceptance criterion

- **Background start with confirmed readiness (L2/L3).**
  `daemon_lifecycle_start_status_restart_stop`: start
  exits 0 only after the endpoint answers; the daemon
  keeps answering after the starting process has
  exited, serves a `--backend daemon` ask, and its
  metadata pid equals the status pid. On Linux,
  `daemon_background_child_leads_its_own_session`
  verifies the child is its own session leader
  (setsid). Windows detachment (DETACHED_PROCESS |
  CREATE_NEW_PROCESS_GROUP) is code-only locally and
  rests on CI.
- **Duplicate prevention.** The same test: a second
  `daemon start` refuses "already running" and the
  pid is unchanged; the pre-existing per-root endpoint
  lock / first-pipe-instance remains the guard
  (`second_daemon_refuses_with_daemon_lock_message`
  still green).
- **Status (L4), including while busy.**
  `daemon_status_and_stop_refusal_while_busy`: with a
  stalled provider holding the execution, status
  exits 0 and reports `execution: active`; the
  lifecycle test pins pid, uptime, protocol 7, config
  root and `execution: idle` when free.
- **Stop / restart (L6).** The lifecycle test:
  restart replaces the pid and the daemon keeps
  answering; stop exits 0, removes `daemon.json`,
  and status then reports stopped (exit 1); the
  shutdown line is in `daemon.log`. Restart inherits
  the invoking environment because start spawns with
  the default (inherited) environment — the fixture
  homes in these tests are themselves selected purely
  through the child's environment.
- **Never silently terminate / discard (L6/L7).**
  While busy, stop refuses naming the active
  execution and the turn then completes normally with
  its exact answer. `daemon_stop_with_retained_session_ends_its_log_exactly_once`:
  stop with one retained session reports
  "discarded 1 retained session(s)" and the session
  log gains exactly one `session_end`, last.
- **Stale metadata and startup failure (L1/L3).**
  `daemon_stale_metadata_is_reported_and_removed`
  (dead-pid metadata: status reports stopped + stale,
  removes the file, a later start succeeds) and
  `daemon_start_failure_is_reported_not_success`
  (metadata path made a directory: the child exits in
  startup, start exits 1 with the log tail, no
  success claim).
- **Operational logs (L5).** `daemon logs` prints
  `daemon.log` from the config root (readiness and
  shutdown lines asserted); it is a regular file the
  child inherits as stdout/stderr, never a pipe or
  terminal; AI session logs stay in their own
  location (the retained-session test's log_dir).
- **Foreground preserved.** All pre-existing
  `DaemonChild` (`--serve-ai`) tests pass unchanged,
  and `daemon_foreground_writes_metadata_and_answers_status`
  pins that the foreground daemon writes the same
  metadata and answers the same status operation.
- **Preservation (L8).** Full suites below; the
  fixture harness is EQUIVALENT in embedded, cold and
  warm modes against the PG1 baselines (provider
  fingerprints and log event sequences identical).
  Embedded remains the default and nothing
  auto-starts the daemon (status/stop on a fresh home
  report stopped / not running).

### Suites (Linux, this machine, 2026-12-13, untruncated logs)

- gev-ai: 297 lib + 30 integration = 327 — baseline
  exact (untouched by PG6). One environment artifact
  on the first run: with TMPDIR pointed at a
  home-disk directory the `gevcard` nobody test could
  not traverse it (the same class of artifact as
  PG5's); with the default TMPDIR the suite is
  fully green.
- gev-cli: bin 154 passed + 2 ignored — baseline
  exact; integration 111 (cli_pipes 52 = PG5's 45 +
  7 new PG6 tests; cli_ask 11, cli_command 13,
  cli_delegate 27, cli_model 4, cli_recovery 1,
  cli_setup 3), exit 0. The bin suite's first run
  failed two update tests with "No space left on
  device" — the 512 MiB tmpfs `/tmp` of this VM —
  and passed in full with TMPDIR on disk; not a code
  issue. The daemon tests also pass with a private
  `XDG_RUNTIME_DIR` set (33/33).
- gev-editor: 627 and rrg root: 259 — baselines
  exact.
- Fixture harness: EQUIVALENT in embedded, cold, and
  warm modes against the PG1 baselines.
- Release `gev`: 13,574,328 → 13,650,768 bytes
  (+76,440 for PG6).

### CI

Submitted on push of the final head; the run
reference is recorded in the delivery report (per
Flowork: submitted, not polled). The decisive legs
are Windows (detachment flags, `pid_alive`, named
pipes under the lifecycle commands) and macOS
(setsid/status/stop), neither of which can be
exercised from this Linux VM.

### Not verified / limitations

- Windows and macOS behavior of the lifecycle
  commands rests on the pending CI run; locally
  everything above is Linux (including the setsid
  session-leader check, which is Linux-only by
  construction; macOS shares the Unix code path).
- Orderly shutdown is the `daemon stop` operation
  (and only it): a daemon killed by signal keeps the
  pre-PG6 guarantee scope — retained sessions do not
  guarantee `session_end`, and its `daemon.json` /
  socket files are left for the stale handling in
  L1 / the existing bind path.
- A pre-PG6 daemon (protocol v7 without the status
  operation) is reported by status as running but
  unmanageable, and stop directs the user to stop
  its process directly; it is never misreported as
  stopped or as a PG6 daemon.
- Status is the minimal L4 set only: no session or
  execution listings, per the prompt.
- The mid-verification VM restart (2026-12-13
  ~21:52 CST) interrupted one suite run; every suite
  was re-run to completion afterwards, so no result
  above rests on the interrupted run.

## Independent evaluation E1 (2026-12-13) — not-yet

Agent: Hana (independent evaluator)
Started: 2026-12-13T22:51:40+08:00 (Jo's brief)
Completed: 2026-12-13T23:40:58+08:00

Evaluated revision: `b26f249`
(`b26f2494d066aa1a0357a72de2faf76d410574f8`, exact tip of
`cli-daemon-g1` at evaluation time; implementation
`61aa8b3` + `1587e86` + close-out `b26f249` on top of the
PG5 closure `63acee4`). Basis: contracts L1–L8 above, read
before the close-out. PG1–PG5 findings carry forward
(PG5 E2 accept at `f255934`); this evaluation concentrates
on the new process-management boundary and re-checks
preservation only where PG6 could have disturbed it.
Method: black-box probes against the actual PG6 binary
(built at `b26f249`), the pre-PG6 protocol-v7 binary
(`f255934`) and the protocol-v6 binary (`61a0037`), with a
counting stub provider, raw IPC consumers, PTY terminal
closure, real process manipulation (SIGKILL/SIGSTOP/
SIGHUP, zombie parents, forged metadata, concurrent
starts/shutdowns, dispatch-vs-shutdown races) on Linux,
source inspection of the lifecycle code, local suite
re-runs, and CI run 49119687834 inspection. No production
changes were made by the evaluator.

**Verdict: not-yet.** The ordinary lifecycle works well —
genuine terminal-closure survival, readiness, status
while busy, active-execution refusal, counted discards
with exactly-once `session_end`, environment-inheriting
restart, and PG1–PG5 preservation all verify. Three
blocking findings stand against L1/L3/L6, and the final
CI run is not green: its Windows test job hung in four
of the new PG6 lifecycle tests and was cancelled at the
90-minute timeout (see B4). Status remains awaiting-evaluation /
awaiting Jo's acceptance; a recommendation is not
acceptance. No merge, no PG7, no capability-profile
implementation, no gevh integration by the evaluator.

### Blocking findings

**B1 — Duplicate daemons for one config root when
`XDG_RUNTIME_DIR` differs between invocations (L1/L3;
prompt: "Prevent duplicate daemons under the same
configuration root").** Reproduced deterministically:
start with a valid private `XDG_RUNTIME_DIR` (daemon pid
A, metadata written); `daemon status` without it reports
"stopped" with the live-metadata note; `daemon start`
without it then succeeds and spawns daemon B for the
same config root, overwriting `daemon.json`. Two
`--serve-ai` processes for one root run simultaneously
(the endpoint socket directory is selected from the
invoking environment, so the per-root endpoint lock does
not contend). Stopping via the second environment stops
B and removes the metadata; A keeps running, now with
no metadata at all, visible only to status invocations
that happen to share its runtime-dir environment. This
is a realistic split (desktop session sets
`XDG_RUNTIME_DIR`; ssh/cron/a different terminal may
not). L1's live-pid metadata is noted and left in place,
but start proceeds anyway; nothing in L1–L8 bounds
duplicate prevention to a single runtime-dir
environment. The endpoint-selection mechanism predates
PG6, but `daemon start` is the new surface that creates
the duplicate while reporting success.

**B2 — Stop/restart of a foreground daemon whose parent
has not reaped it: false 10 s timeout, restart leaves no
daemon (L6).** Reproduced deterministically: foreground
`gev --serve-ai` as a child of a non-reaping parent
(supervisor/embedder pattern); `gev daemon restart`
accepts shutdown, the daemon exits 0 promptly, but stop
confirmation polls `pid_alive` (`kill(pid, 0)`), which
reports the zombie as alive for the full bound, then
reports "the daemon accepted shutdown but did not exit
within 10s" (false — it had exited) and exits 1;
restart therefore aborts and no replacement daemon is
started (metadata gone, nothing running). Plain
`daemon stop` shows the same false timeout. Scope
honestly: an interactive or script shell reaps its
background children, and the bash foreground+restart
case verified clean (0.3 s); the defect needs a parent
that does not reap (or an init/subreaper that does not,
for the background daemon). L6 promises foreground
participation in the same stop/restart contracts and
honest timeout reporting; neither holds in this case.
The same zombie blindness makes status leave a killed
daemon's metadata in place with the "endpoint does not
answer" note (start still recovers by overwriting).

**B3 — Dispatch-vs-shutdown admission is not mutually
excluded by construction (L6: active execution is never
terminated; shutdown refuses while the permit is
occupied).** The accept loop loads `shutdown_claimed`
then swaps `busy`; `shutdown_daemon` loads `busy` then
swaps `shutdown_claimed`. Load-then-store on both sides
admits the interleaving: accept loads
`shutdown_claimed=false`, shutdown loads `busy=false`,
shutdown claims and replies "accepted", accept swaps
`busy=true` and dispatches the execution — which the
shutdown thread then kills with `process::exit(0)`
150 ms later, mid-execution, after a provider request
may already have been sent. Evidence level, stated
plainly: this was **not observed** in ~1,600 race trials
(500 barrier-synchronized trials under CPU load, 900
SIGSTOP-aligned trials across delay sweeps, 227 initial
trials; every trial resolved dispatch-first with the
execution completing, or shutdown-first with Busy
admission and zero provider requests). The window is
two adjacent atomic operations on each side. It is
recorded as blocking because the contract guarantee
does not hold by construction and the brief asked
specifically that no execution be admitted after
shutdown commits; the fix is small (claim-then-check
ordering with appropriate ordering, or one lock/CAS
state). If Jo prefers to treat an unobserved
nanosecond-window race as non-blocking, B1/B2/B4 still
stand.

**B4 — Final CI run 49119687834 at exact `b26f249`
failed: the Windows test job hung in the new PG6
lifecycle tests.** 11 of 12 jobs succeeded
(ubuntu/macos-15/macos-15-intel test, lifecycle and
installer on all four OSes, Windows lifecycle and
installer). `test (windows-latest)` was cancelled at
the 90-minute job timeout (14:10:07Z–15:40:10Z; the
whole Windows test job took ~5 minutes in the PG5 runs
49100733409/49090632468). Its log names the hanging
tests: `daemon_lifecycle_start_status_restart_stop`,
`daemon_stale_metadata_is_reported_and_removed`,
`daemon_status_and_stop_refusal_while_busy` and
`daemon_stop_with_retained_session_ends_its_log_exactly_once`
each "has been running for over 60 seconds" from
14:16:38Z and never completed, while
`daemon_foreground_writes_metadata_and_answers_status`
and `daemon_start_failure_is_reported_not_success`
passed. The four hanging tests are exactly those that
start a background daemon and later stop/restart it;
the two passing PG6 tests never stop a background
daemon. That pattern points at the Windows background
start/stop path itself (detached spawn, readiness or
stop confirmation over named pipes / `pid_alive`), not
at test infrastructure, but which call hangs cannot be
determined from the log alone and no Windows machine is
available here. Windows detachment
(`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`),
`pid_alive`, and named-pipe lifecycle behavior
therefore have failing, not merely absent, evidence at
this head; L2's Windows leg is unproven and the
lifecycle commands as tested do not complete on
Windows.

### Verified per brief item

1. **Genuine background operation.** Verified by actual
   terminal closure on Linux, not flags alone: daemon
   started from an interactive bash that was the PTY
   session leader; closing the PTY master delivered
   SIGHUP (shell exited rc=-1, a control `sleep` in the
   session died); the daemon (own session leader,
   `tty_nr=0`, reparented) remained operational —
   status and a provider ask succeeded afterwards.
   Separately, the launching parent shell was SIGKILLed
   and its process group SIGHUPed; daemon unaffected,
   ask succeeded. What this does not establish: macOS
   terminal closure (same Unix setsid path; CI lifecycle
   test asserts start/status/stop but the session-leader
   assertion is `cfg(target_os = "linux")` only, and no
   CI test closes a terminal) and Windows console
   closure (no CI test closes a console; detachment
   flags are code-only, and see B4).
2. **Readiness, concurrent start, duplicates, partial
   failure, timeout.** Start returns in ~0.1 s only
   after status answers with the metadata instance;
   sequential duplicate start refuses (pid unchanged,
   nothing spawned); second foreground daemon refuses
   with the lock message, metadata untouched. Ten
   concurrent starts produced exactly one daemon and no
   orphans in every run, but success reporting is
   nondeterministic: 2, 3 and 6 of 10 starts reported
   "started (pid <winner>)" across runs (losers whose
   child had not yet been observed exiting), the rest
   refusing "already running" or "exited during
   startup" — one daemon guaranteed, duplicate
   *reporting* not prevented (non-blocking, below).
   Startup failures are honest: metadata path a
   directory, log path a directory, and control endpoint
   blocked by a non-socket file each exit 1 with the log
   tail, no success claim, no orphan process or
   metadata, and start succeeds once the blocker is
   removed (stale ask socket handled). Startup timeout
   (child SIGSTOPped during startup): start fails at
   the 10 s bound with the log tail, but the child is
   left running and, once resumed, becomes a fully
   manageable daemon that start had reported as failed
   (non-blocking limitation, below). Duplicate
   prevention across differing `XDG_RUNTIME_DIR` fails:
   B1.
3. **Identity and config-root isolation.** Dead-pid
   metadata: status reports stopped+stale and removes
   it. Corrupt metadata: status stopped, file left;
   start overwrites and succeeds. Live unrelated pid in
   metadata with no daemon: status stopped with the
   uncertain note, file left, the unrelated process
   never signalled; stop reports not running and leaves
   it untouched; start replaces the metadata with the
   real daemon. Forged metadata (unrelated live pid +
   wrong instance) while a daemon runs: status reports
   the endpoint daemon's true pid, duplicate start
   still refused, stop stops the endpoint daemon and
   removes the forged file, unrelated process untouched
   — safe, but status/stop never compare metadata
   against the endpoint answer, so L1's tuple
   verification is only actually performed by start's
   readiness check (non-blocking, below). Two config
   roots (`GEV_CONFIG_DIR`) ran simultaneously with
   distinct pids/instances; stopping one (discarding
   its retained session) left the other answering asks.
4. **Status accuracy/responsiveness; pre-PG6 v7.**
   While a gated provider held the execution, status
   answered in ~3 ms reporting `execution: active`
   (raw frame `busy: true`, correct pid/instance/
   version/root); idle after completion. Against the
   actual pre-PG6 v7 daemon: PG6 status reports
   "running (pre-PG6 daemon…)" rc 0, stop refuses
   directing the user to stop its process, start and
   restart refuse as duplicate, the old daemon is never
   killed, and asks work in both directions (PG6 client
   ↔ v7 daemon, v7 client ↔ PG6 daemon) with exact
   provider counts. Against a protocol-v6 daemon,
   however, PG6 status reports "stopped" and stop
   "not running" while it runs (the incompatible-version
   reply is classified NotRunning); start then fails
   honestly via the endpoint lock with the log tail,
   and the v6 daemon is never killed (non-blocking,
   below). A silent fake control endpoint makes status
   report "stopped" after ~5.4 s and stop "not running"
   after ~5.1 s (the 5 s IO timeout) — bounded, but
   the diagnostic asserts absence where there is only
   silence.
5. **Shutdown races.** ~1,600 dispatch-vs-shutdown
   trials as detailed in B3: no admission after
   shutdown accepted was observed, provider counts
   proved no execution was dispatched on
   shutdown-first trials, and dispatch-first executions
   completed with their exact answer. Eight concurrent
   shutdown frames: exactly one accepted, seven
   "already in progress", daemon gone. Inside the
   150 ms post-accept window, a new dispatch is
   answered Busy and no provider request is made.
   Concurrent stop+start (5 trials): start refuses
   "already running", stop succeeds, final state
   stopped. The construction gap is B3.
6. **Active-execution stop/restart refusal.** Both
   connection-bound and detached active executions:
   stop and restart refuse naming the active execution,
   same pid throughout, execution then completes with
   its exact answer (detached result collectable via
   `--attach`), provider count exact, stop succeeds
   afterwards. Nothing silently cancelled.
7. **Idle shutdown discards.** With 2 retained sessions
   (logged), 2 uncollected detached records and an
   attached consumer holding one record: stop reported
   "discarded 2 retained session(s), 2 uncollected
   execution record(s)" in ~0.2 s, matching the
   `daemon.log` shutdown line; each session log gained
   exactly one `session_end`, last; metadata removed,
   daemon process gone, attached consumer observed EOF,
   discarded record unknown after restart, provider
   count exact. Socket files remain on disk after stop
   (stale-socket handling on next bind verified);
   metadata removal is the L6 promise and it holds.
8. **Restart environment.** Counting proxies proved the
   environment story end-to-end: daemon started with
   `HTTP_PROXY`→proxy1 served via proxy1 (absolute-form
   POST recorded, direct stub untouched) even though
   the asking client had no proxy; restart invoked with
   proxy2 moved traffic to proxy2 with proxy1's count
   frozen; restart with no proxy went direct — the old
   daemon's environment does not leak into the
   replacement.
9. **Operational logging, foreground, diagnostics.**
   `daemon.log` in the config root holds readiness and
   shutdown lines only — no answers, questions or
   session events; AI session logs stay in `log_dir`
   with unchanged shape; `daemon logs` prints the file
   exactly, rc 1 with a plain message when none exists.
   Foreground `--serve-ai` is preserved: ready line,
   metadata, status, asks, and stop via the lifecycle
   commands (subject to B2's parent-reaping scope).
   Diagnostic inaccuracies found: B2's false timeout,
   the v6/silent-endpoint "stopped" reports (item 4),
   concurrent-start success reporting (item 2), and the
   help line no longer states the daemon's own
   proxy-environment/restart guidance that PG2 added.
   `daemon logs` and the startup-failure log tail read
   the whole log file into memory; with `daemon.log`
   symlinked to `/dev/full` the tail read never
   terminated and the start process was OOM-killed past
   the L3 bound (artificial, but the log is append-only
   with no rotation, so the read is unbounded in
   proportion to log size).
10. **Preservation, counts, protocol, CI.**
    Stateless-default equivalence PG6 vs v7 binaries:
    embedded ask (no daemon auto-started — status
    afterwards rc 1) and daemon ask produced identical
    rc/stdout, byte-identical provider bodies, and
    identical normalized log payloads (only
    timestamps/ids/base-url/log-dir normalized).
    Protocol stays v7; lifecycle frames are additive on
    the control endpoint. Local suite re-runs at
    `b26f249` reconcile with the close-out counts:
    gev-ai 297+30=327, gev-cli integration 111
    (cli_pipes 52 incl. 7 new PG6 tests, cli_ask 11,
    cli_command 13, cli_delegate 27, cli_model 4,
    cli_recovery 1, cli_setup 3), gev-editor 602+25=627,
    rrg 195+64=259 — all green. gev-cli bin suite:
    152 passed + 2 ignored + 2 update-test failures on
    the default TMPDIR, the same pair the close-out
    attributes to the 512 MiB `/tmp` tmpfs; rerun with TMPDIR on disk, both pass (3/3 component_update tests, 304.76 s), so the bin count reconciles at 154 passed + 2 ignored.
    CI run 49119687834 at exact
    `b26f2494d066aa1a0357a72de2faf76d410574f8`: see B4 —
    11/12 jobs success, Windows test job cancelled at
    the 90-minute timeout with four PG6 lifecycle tests
    hanging. What CI actually exercises on
    Windows/macOS, by test source: the seven PG6 tests
    (lifecycle, stale metadata, start failure, busy
    status/stop-refusal, retained-session stop,
    foreground metadata) run on all platforms;
    session-leader assertion is Linux-only; no platform
    closes a real terminal/console in CI, so terminal
    survival beyond Linux rests on the detachment
    mechanism, not on exercised evidence.

### Non-blocking findings and limitations

- Concurrent-start success reporting (item 2): L3's
  duplicate refusal is only guaranteed when the daemon
  already answers at the pre-check; racing starts can
  each report success naming the winner. One daemon is
  guaranteed by the endpoint lock; no orphan results.
- Startup-timeout orphan (item 2): L3 bounds the wait
  and forbids false success, but does not promise to
  kill the child; a slow/hung child left behind can
  become the running daemon after start reported
  failure. It remains manageable (status/stop find it).
- Metadata tuple verification (item 3): status/stop
  trust the per-root endpoint answer without comparing
  `daemon.json`; mismatched metadata is neither flagged
  nor corrected while a daemon runs. No wrong process
  can be targeted this way (nothing is signalled by
  pid), so this is a diagnostic/L1-literal gap, not a
  safety one.
- Protocol-v6 daemon misreported as stopped/not
  running (item 4): L4's old-daemon promise is written
  against the pre-PG6 v7 daemon, which verifies; the
  incompatible-version reply from older daemons falls
  into NotRunning. Start still fails honestly via the
  lock. The close-out's "never misreported as stopped"
  should be scoped to v7.
- Silent-endpoint diagnostics (item 4): status/stop
  assert stopped/not-running after the 5 s IO timeout
  where the endpoint merely did not answer; stop's
  total can likewise overshoot its 10 s bound by an IO
  timeout when replies hang.
- Whole-file log reads (item 9): `daemon logs` and the
  failure tail read all of `daemon.log`; append-only
  with no rotation. `/dev/full` symlink demonstrated
  unbounded read/OOM past the L3 bound.
- Socket files persist after orderly stop (item 7);
  handled as stale on next bind. Killed-daemon scope
  (no `session_end` guarantee, stale metadata/socket
  left for L1 handling) matches the close-out's stated
  limitation. Status remains the minimal L4 set, per
  the prompt. Help text dropped the proxy/restart
  guidance (item 9).

### Not verified

- Windows and macOS lifecycle behavior beyond CI test
  source and the 11 successful CI jobs: no Windows or
  macOS machine here; Windows console closure and
  macOS terminal closure unexercised anywhere (item 1);
  which Windows call hangs in B4 is undetermined.
- The B3 interleaving was not observed in ~1,600
  trials; its existence rests on source inspection.
- Fixture-harness equivalence was not re-run; item 10's
  binary-level equivalence probe covers the same
  preservation claim at smaller scope. Release binary
  size was not re-measured (debug build used for
  probes).
- Long-uptime behavior (log growth, uptime overflow,
  pid reuse during stop confirmation) not exercised.

Status: **awaiting Jo's acceptance** (E1 verdict:
not-yet; blockers B1–B4). No production changes, no
merge, no PG7, no gevh integration by the evaluator.

## Corrective round (2026-12-13) — E1 not-yet; Jojo's decisions

Agent: Ether
Started: 2026-12-13T23:51:12+08:00 (Jojo's corrective brief;
the exact start time is taken from his message timestamp —
the system clock at the time of recording reads
2026-12-14T00:0x+08:00; the brief's time is used rather
than guessed)
Status: awaiting evaluation (corrective round complete)
Completed: 2026-12-14T00:05:31+08:00

Jojo's decisions, verbatim in substance:

1. B1: Establish authoritative daemon ownership per
   canonical configuration root, independent of
   `XDG_RUNTIME_DIR` and other environment-dependent
   endpoint locations. Ensure clients can discover the
   existing daemon across differing runtime-directory
   environments. Prevent duplicate ownership by
   construction.
2. B2: Correct stop/restart completion detection. A
   terminated but unreaped process must not be
   classified as a running daemon. Do not rely on PID
   existence alone.
3. B3: Replace independent busy/shutdown admission
   decisions with one synchronized lifecycle state.
   Dispatch and shutdown must be mutually exclusive by
   construction. The absence of a reproduced race does
   not waive this requirement.
4. Correct concurrent-start success reporting,
   startup-timeout child cleanup, metadata mismatch
   handling and misleading stopped/not-running
   diagnostics for unresponsive or incompatible
   daemons.
5. Bound startup diagnostic reads and validate
   operational log file types. Restore
   proxy-environment/restart documentation. Full log
   rotation remains deferred.
6. B4: The Windows lifecycle test hang requires
   native Windows investigation. Identify the
   suspected blocking paths and prepare bounded
   reproduction tests with stage diagnostics. Do not
   blindly repeat remote CI runs. Codex will assist
   with native Windows verification.

### Amended contracts (established before implementation)

**L1′ (amends L1/L3; B1).** Daemon ownership is keyed
by the canonical configuration root ALONE. On Unix
the endpoint directory is FIXED at
`/tmp/gev-ai-<uid>/` — `XDG_RUNTIME_DIR` and every
other environment variable are ignored for endpoint
selection (production `endpoint()` and the test
helper share the rule). The same root therefore maps
to the same ask/control endpoints and the same
endpoint lock file in every invoking environment, so
clients discover the existing daemon across differing
runtime-directory environments and a second daemon
for the root cannot bind: duplicate prevention by
construction, not by environment agreement. (This
supersedes the PG2-era XDG endpoint selection; the
socket directory stays owner-private 0700 and the
path-length bound is unchanged. Windows named pipes
are already environment-independent and unchanged.)
Metadata handling per L1 stands, with L3′ mismatch
rules below.

**L6′ (amends L6; B2).** "Running" means the process
exists AND has not terminated. The lifecycle
running-check is platform termination-aware: on
Linux a `/proc/<pid>/stat` state of Z (zombie) or X
counts as not running even though `kill(pid, 0)`
succeeds; on macOS the process state is read via
`ps` for the same distinction; on Windows the check
is `OpenProcess` plus `GetExitCodeProcess` (a
terminated process whose object still exists is not
running). Stop/restart confirmation, stale-metadata
classification and start's stale cleanup all use
this one check. PID existence alone is never the
criterion.

**L6″ (amends L6; B3).** Admission and shutdown share
ONE synchronized lifecycle state: a mutex-guarded
phase, `Accepting { busy }` or `ShuttingDown`. The
execution permit is issued only by an atomic
transition of that state (Accepting + not busy →
busy); shutdown is claimed only by an atomic
transition of the same state (Accepting + not busy →
ShuttingDown; busy → refusal with the state
unchanged; ShuttingDown → already in progress). The
permit's release transitions the same state back to
not-busy. Dispatch and shutdown are therefore
mutually exclusive by construction: no interleaving
of separate flag loads/stores can admit an execution
after shutdown commits, and no shutdown can commit
while a permit is outstanding. Status reads the same
state.

**L3′ (amends L3; decision 4).** (a) Concurrent
starts: a start reports success only when the
answering daemon's pid is the pid of the child IT
spawned (and the metadata instance matches). If its
child exits and a different daemon answers, the start
reports "already running" (refusal, exit 1) — never
success and never "exited during startup". If its
child is still running but a different daemon
answers, the start kills its own child first, then
reports the refusal. (b) Startup timeout: on expiry
the start kills and reaps its child before reporting
failure; if the dying child had written metadata
naming itself, that metadata is removed when the
child is confirmed not running. A start failure
never leaves its child behind. (c) Metadata mismatch:
the endpoint answer is authoritative; when readable
metadata disagrees with it (pid or instance),
status says so explicitly (a mismatch note naming
both) while reporting the endpoint daemon's true
values; stop targets the endpoint daemon (never a
pid) as before. (d) Diagnostics: query outcomes are
classified Running / pre-PG6 v7 (OldDaemon) /
Incompatible (a daemon answered with a
protocol-version refusal) / Unresponsive (the
endpoint accepted but did not answer within the IO
timeout, or the reply was unreadable) / NotRunning
(no endpoint). Status and stop must never report
"stopped"/"not running" for the Incompatible or
Unresponsive classes: status reports the daemon as
present-but-unmanageable (exit 1), stop refuses with
the reason (exit 1).

**L5′ (amends L5; decision 5).** All reads of
`daemon.log` are bounded and type-checked: the file
must be a regular file (symlinks followed to their
target's type) before it is read or appended to by a
lifecycle command; a non-regular target (device,
directory, fifo) is refused with a plain error. The
startup-failure tail reads at most the last 8 KiB
(seek from end). `daemon logs` streams the file to
stdout in chunks — memory use does not grow with log
size. `daemon start` refuses before spawning when an
existing `daemon.log` is not a regular file. Full
log rotation remains deferred (Jojo's decision); the
unbounded-growth concern is recorded, not solved.
The `--serve-ai` help line again documents the
daemon's own proxy-environment ownership and that a
restart picks up new settings (restoring the PG2
guidance PG6 dropped).

**L2′ (amends L2; B4).** The Windows lifecycle hang
(CI run 49119687834: the four tests that start and
later stop a background daemon hung past 60 s each;
the two PG6 tests that never stop a background daemon
passed) is treated as a defect in the Windows
start/stop path until native evidence says otherwise.
Suspected blocking paths, in order of fit:
(1) handle inheritance — `daemon start` is typically
invoked by a parent capturing its output through
pipes (a test harness, CI); on Windows the daemon
spawn inherits every inheritable handle of the start
process, including the write ends of the start
process's own captured stdout/stderr pipes, so the
parent's read-for-exit never sees EOF while the
daemon lives and the INVOKING command appears to hang
inside `daemon start` itself. Mitigation implemented
in this round: before spawning on Windows, the start
process clears the inherit flag on its standard
handles (`SetHandleInformation`), so the daemon
cannot inherit them. (2) `pid_alive` true forever for
a terminated process whose object persists while any
handle is open — addressed by L6′'s exit-code check.
(3) Named-pipe connect/accept stalls in the readiness
or stop-confirmation loops — bounded by the existing
IO timeouts per attempt, but the loops' total bound
relies on `pid_alive`, so (2) poisons (3).
(4) The daemon's shutdown path (`process::exit` from
a spawned thread while overlapped pipe IO is
outstanding) not terminating the process.
Verification strategy for this round (per Jojo): all
PG6 lifecycle tests invoke lifecycle commands through
a BOUNDED runner (per-command deadline, kill on
expiry) that records a stage log (command, stage,
elapsed, daemon.log tail on failure), so any
recurrence fails fast with diagnostics instead of
stalling a 90-minute job; local (Linux) verification
runs in full; remote CI is submitted ONCE at
close-out and not repeated blindly — native Windows
determination (which path actually blocks, and
whether the mitigation fixes it) is Codex's, with
the stage diagnostics prepared for that work.

L2, L4, L7 and L8 otherwise stand as written; L4's
"never misreported" wording is read through L3′(d)'s
classification.

## Corrective close-out (2026-12-14) — implemented, awaiting evaluation

Implementation at `69bcd71` (contracts at `cb20ae5`),
on top of E1 (`ad049ff`). Each E1 blocker and each of
Jojo's decisions, addressed:

- **B1 (L1').** Production Unix `endpoint()` now
  selects a FIXED `/tmp/gev-ai-<uid>/` directory —
  `XDG_RUNTIME_DIR` and all other environment are
  ignored for endpoint selection; the test helper
  shares the rule. The canonical config root alone
  keys ownership: same endpoints, same lock file,
  every environment. Regression test
  `daemon_xdg_environments_share_one_daemon`: start
  under a private XDG_RUNTIME_DIR, then status /
  duplicate-start / stop from an environment without
  it — one daemon throughout. (This supersedes the
  PG2-era XDG endpoint selection deliberately; the
  PG2 daemon-side config/proxy authority is
  untouched, and the daemon tests also pass with a
  private XDG_RUNTIME_DIR set in the environment.)
- **B2 (L6').** `process_running` (renamed from
  `pid_alive`) is termination-aware: Linux reads
  `/proc/<pid>/stat` (Z/X = not running), macOS reads
  state via `ps`, Windows uses `OpenProcess` +
  `GetExitCodeProcess` (STILL_ACTIVE required).
  Stop/restart confirmation, stale classification
  and start cleanup all use it. Regression test
  `daemon_stop_confirms_for_unreaped_zombie`: a
  foreground daemon whose parent never reaps it is
  stopped and confirmed in well under the bound
  (the E1 false 10 s timeout case).
- **B3 (L6'').** The two atomics are gone. Admission,
  shutdown claim and status all transition/read ONE
  mutex-guarded `Lifecycle` phase
  (`Accepting { busy }` / `ShuttingDown`); the permit
  is issued and released only through it. Unit test
  `lifecycle_state_makes_dispatch_and_shutdown_mutually_exclusive`
  pins: held permit → shutdown refuses with state
  unchanged; claimed shutdown → no admission; second
  claim → Already. All pre-existing race-sensitive
  behavior (busy refusal, Busy admission inside the
  shutdown window, concurrent shutdowns) still
  passes in the daemon suites.
- **Decision 4 (L3').** (a) Concurrent starts:
  success requires the answering daemon's pid to
  equal the spawned child's pid plus the metadata
  instance; a loser kills its own child if needed
  and reports "already running".
  `daemon_concurrent_starts_report_success_once`
  (6 racing starts: exactly one success, every loser
  "already running", one daemon). (b) Startup
  timeout: the start kills and reaps its child and
  removes the child's own metadata before reporting
  failure — implemented in the timeout branch; not
  directly test-covered (no stall injection exists
  short of stopping the child externally; recorded
  honestly). (c) Metadata mismatch: status prints a
  "metadata disagrees" note naming both pids and
  reports the endpoint daemon's true values;
  `daemon_metadata_mismatch_is_flagged_and_endpoint_wins`.
  (d) Diagnostics: query outcomes are now
  Running / OldDaemon / Incompatible / Unresponsive /
  NotRunning; status and stop never report the
  middle classes as stopped/not running
  (`daemon_incompatible_endpoint_is_not_reported_stopped`,
  `daemon_unresponsive_endpoint_is_not_reported_stopped`
  — fake endpoints in-test).
- **Decision 5 (L5').** `daemon.log` handling:
  regular-file validation before append (start),
  before read (logs) and in the tail; the tail reads
  at most the last 8 KiB by seeking; `daemon logs`
  streams via `io::copy`. The E1 `/dev/full` read
  path is closed by the type check (a device is not
  a regular file). The `--serve-ai` help line again
  states the daemon's own proxy-environment ownership
  and that a restart picks up new settings. Full log
  rotation remains deferred, per Jojo.
- **B4 (L2').** Suspected blocking paths are
  recorded in the amended contracts (handle
  inheritance first). The mitigation for path (1) is
  implemented: on Windows, `daemon start` clears the
  inherit flag on its standard handles before
  spawning, so the daemon cannot inherit the write
  ends of a capturing parent's pipes. Path (2) is
  addressed by L6'. All PG6 lifecycle tests now run
  lifecycle commands through a bounded runner
  (30 s per command, kill on expiry) that writes a
  stage log (`daemon-test-stages.log` in the fixture
  root: every command, its exit code and elapsed)
  and fails WITH the stage log and daemon.log
  attached — a recurrence fails fast with evidence
  instead of stalling a job.

### Suites (Linux, this machine, 2026-12-14)

- gev-ai: 297 + 30 = 327 — baseline exact.
- gev-cli: bin 155 passed + 2 ignored (154 + the new
  Lifecycle unit test); integration 117 (cli_pipes
  58 = 52 + 6 corrective tests, cli_ask 11,
  cli_command 13, cli_delegate 27, cli_model 4,
  cli_recovery 1, cli_setup 3). One combined-run
  failure, investigated: `cli_delegate`'s
  `extension_launch_releases_the_registry_lock_while_the_child_is_running`
  failed once inside the long combined run (a
  timing-sensitive registry-lock test in extension
  code this round does not touch) and passes
  standalone (27/27) and in its own target run; the
  remaining targets were then run individually and
  are all green. Recorded as a load flake, not
  hidden.
- gev-editor: 627; rrg root: 259 — baselines exact.
- Fixture harness: EQUIVALENT in embedded, cold and
  warm modes against the PG1 baselines.
- Release `gev`: 13,650,768 → 13,654,160 bytes
  (+3,392 for the corrective round), Linux x86-64.

### Remaining Windows verification requirements (for Codex's native run)

_(Answered natively by Hermes on 2026-12-14 — see the native Windows
round section at the end of this file and
`tasks/archive/2026-12-14-pg6-windows-native.md`.)_

Per Jojo's decision 6, remote CI is submitted ONCE
for this head and not repeated blindly; the Windows
determination is a native one. What it must settle:

1. Whether the four B4 tests
   (`daemon_lifecycle_start_status_restart_stop`,
   `daemon_stale_metadata_is_reported_and_removed`,
   `daemon_status_and_stop_refusal_while_busy`,
   `daemon_stop_with_retained_session_ends_its_log_exactly_once`)
   now complete. If any exceeds the bounded runner's
   30 s deadline, the failure message carries the
   stage log: the last RUN line without a DONE line
   names the exact hanging command (start vs status
   vs stop vs restart), which discriminates the
   suspected paths — start ⇒ handle inheritance or
   readiness; stop ⇒ pipe connect/accept or the
   daemon's shutdown exit; status ⇒ pipe connect.
2. Whether `daemon start` invoked from a parent that
   captures its output through pipes returns while
   the daemon keeps running (the handle-inheritance
   hypothesis, path 1) — the lifecycle test exercises
   exactly this shape; its stage log shows start's
   elapsed time.
3. `process_running`'s exit-code check on a
   terminated-but-held process object (path 2) —
   exercised indirectly by every stop confirmation.
4. Windows console closure with a background daemon
   (detachment), which no CI test exercises anywhere
   (E1 item 1) — a manual check: start from a console,
   close the console, confirm status/ask from a new
   console.

macOS: the lifecycle code paths are the Unix ones
verified locally (setsid, /tmp endpoints); the
`ps`-based zombie check is macOS-only code that
Linux cannot compile-check — the macOS CI leg is
its first execution.

Status: **awaiting evaluation**.

## Native Windows round (2026-12-14) — B4 cause established and resolved

Agent: Hermes (DeepSeek-V4.1-flash), taking over the native Windows
portion because Codex was unavailable.
Started: 2026-12-14T11:43:00+08:00
Completed: 2026-12-14T12:20:00+08:00

Full record, evidence tables and reproduction steps:
`tasks/archive/2026-12-14-pg6-windows-native.md`. Everything below was run on
native Windows (MSVC toolchain, `stable-x86_64-pc-windows-msvc`,
rustc 1.100.0) against isolated configuration roots with a
deterministic local provider; the user's installed gev, configuration
and credentials were not touched.

**1. The compilation failure (CI run 49131814338).** Reproduced
exactly (E0432, `daemon.rs:1372`, `System::Console` configured out)
and fixed by adding `Win32_System_Console` to the Windows-only
`windows-sys` features in `cli/Cargo.toml`. No crate entered the
tree.

**2. B4's cause — Windows handle inheritance, and L2' resolves it.**
The four tests now pass individually on native Windows
(`daemon_lifecycle_start_status_restart_stop` 1.17 s,
`daemon_stale_metadata_is_reported_and_removed` 0.46 s,
`daemon_status_and_stop_refusal_while_busy` 0.66 s,
`daemon_stop_with_retained_session_ends_its_log_exactly_once`
0.46 s). That the L2' correction is the cause was established by A/B,
not inferred:

- With the inherit-clearing block disabled, the lifecycle test
  reproduces the CI symptom verbatim ("has been running for over 60
  seconds"), the stage log ends at `RUN gev ["daemon","start"]` with
  no DONE line, the 30 s command deadline never fires (so nothing was
  waiting on a child), and the spawned daemon is still alive. The
  blocking operation is the *caller's* read-for-exit on the `daemon
  start` stdout pipe.
- A standalone probe shows the pipe reaches EOF only when that daemon
  is killed (T+8.3 s), and at T+150 ms with L2' restored while the
  daemon keeps running. The detached child inherited the write ends
  of the invoking command's captured stdout/stderr, so `daemon start`
  succeeded in ~150 ms and the capture never ended. That is L2'
  path (1), confirmed rather than suspected; L6' and the named-pipe
  loops are not implicated.

**3. Correction made this round.** The lifecycle tests' bounded runner
had one unbounded wait left — the post-exit collection of the capture
pipes (`out_rx.recv()`, no deadline), which is exactly where B4
manifested. It now uses a 10 s `DRAIN_DEADLINE` and a shared
`diagnostics()` helper, so the defect fails fast with the stage log
and `daemon.log` attached: with L2' disabled the test now FAILS in
10.26 s naming the inherited pipe (previously it stalled for the
whole CI job); with L2' restored it passes in 1.17 s. No production
behaviour was changed beyond the compile fix.

**4. This section's earlier Windows list, answered.**

1. The four B4 tests complete (see the timings above); no command
   exceeds the runner's deadline.
2. `daemon start` from a parent capturing stdout/stderr through pipes
   returns in ~150 ms while the daemon keeps running (verified both
   ways).
3. `process_running`'s exit-code check verified directly: a
   force-killed foreground daemon whose parent never reaps it → status
   reports stopped and removes the stale metadata, stop reports not
   running, while `OpenProcess` alone still resolves the dead pid (the
   pre-L6' criterion that would have misreported it).
4. Console closure verified natively, no human needed: the daemon was
   started from a batch file in a separate real console window, the
   window was closed (graceful taskkill → WM_CLOSE, as clicking the
   close box does), and the daemon survived, answered status from a
   fresh console, and answered an ask.

All eight Stage 3 behaviours were verified the same way (capturing
parent, background independence, named-pipe readiness and raw
shutdown, duplicate-start prevention, stop/restart and terminated
detection, active-execution refusal, exactly-once `session_end`,
console closure): 27/27 checks pass in the committed harness
`scripts/verify-pg6-windows.py`.

**5. Suites on Windows.** `cargo test --all` in `cli/`: no failures
(bin 154 + 2 ignored; `cli_pipes` 40, `cli_ask` 11, `cli_command` 11,
`cli_delegate` 25, `cli_model` 4, `cli_recovery` 1, `cli_setup` 3 and
3 more, 32 s). Windows counts are lower than the Linux baselines only
because `#[cfg(unix)]` tests are not compiled there (25 in
`cli_pipes`). `cargo build --release --locked --bin gev` builds clean
(8,863,232 bytes, Windows x86-64).

**6. Left over.** CI was not submitted (per the brief). macOS's
`ps`-based zombie check still has no native execution. The L2'
mitigation covers the standard handles only: a parent holding *other*
inheritable handles (a log pipe, a job object) would still leak them
into the daemon — closing that needs a `STARTUPINFOEX` handle list,
which `std::process::Command` cannot express; not observed, and
recorded rather than fixed. Long-uptime behaviour, pid reuse and the
fixture-harness equivalence were not re-run on Windows.

Status: **awaiting evaluation**.

## Cross-platform integration and the macOS attach-replay failure (2026-12-14)

Agent: Hermes (DeepSeek-V4.1-flash)
Started: 2026-12-14T12:22:00+08:00
Completed: 2026-12-14T13:05:00+08:00
Record: `tasks/archive/2026-12-14-pg6-integration-macos.md`.

The four native-Windows commits (`3d2e8d3` compile fix, `de81a74` runner
bound, `15462d0` record + verification harness, `cc2d60c` MAP entry) sit
directly on the PG6 base `332799a`, which is also `origin/cli-daemon-g1`;
integration is a pure fast-forward with no merge commit.

**E1's remaining macOS failure, resolved as a test assumption.** CI run
49131814338's `test (macos-15)` job failed only
`daemon_attach_replays_events_after_the_named_sequence` (panic at
`cli_pipes.rs:2121:51`, `Option::unwrap()` on a non-event frame; 56 passed,
1 failed). Of the three replies `attach_consumer` can send there, 'collected'
and 'beyond the end' are excluded by construction (no `collect` frame was
ever sent by that consumer; the cursor sat inside a buffer that never
shrinks). The reachable reply is the consumer-slot refusal, which PG5's
contract deliberately allows: the daemon learns of a closed consumer from
its own read, and the repo already ships `raw_attach_retry` for exactly
this ('retrying while a previous consumer's detach is still being
processed'), used by the four other attach tests. The failing test was the
only one attaching once, unguarded, right after `drop()`. Reproduced on
Linux x86-64 under CPU saturation (10 of 40 runs failed with the identical
panic; 20/20 on an idle machine), so it is a load-sensitive race in the
test, not a release-synchronization defect and not macOS-specific.

Correction: that test now uses the bounded, refusal-gated retry and reports
the offending frame on failure; a new deterministic test
`daemon_attach_refuses_while_a_consumer_is_attached` pins the refusal (with
the first consumer provably still open) and the release after it closes;
the protocol text records the refusal as a transient admission answer that
a client retries. Post-fix soak: 40/40 replay and 30/30 contract tests under
the same load that failed 10/40 before; Linux `cli_pipes` 59/59.

Windows state is unchanged by this round (both attach tests are
`#[cfg(unix)]`): `cargo test --all` green (51 s), harness 27/27,
release `--locked` build clean; Linux `cargo test --all` green
(bin 155 + 2 ignored, `cli_pipes` 59).

**CI.** The four Windows commits plus this correction were pushed to
`cli-daemon-g1` as a fast-forward (`332799a..9c22713`; the remote ref
was read back through the API and matches). Final cross-platform run:
**49214536521**, https://github.com/black-ether/gev/actions/runs/49214536521
— submitted at close-out and left queued, not polled (AGENTS.md). It is
the first execution of the macOS `ps`-based zombie check, of the
Windows release/installer jobs at this head, and of the corrected
attach-replay test; until it reports, those remain CI-pending rather
than verified.

Status: **awaiting evaluation** (Hana's E2).

## Independent evaluation E2 (2026-12-14) — accept

Agent: Hana (independent evaluator)
Started: 2026-12-14T15:11:19+08:00 (Jo's brief)
Completed: 2026-12-14T15:19:06+08:00

Prompt (Jo, 2026-12-14, verbatim):

> Perform independent PG6 E2 evaluation at `c5810c9` on `cli-daemon-g1`.
>
> Hermes completed both the native Windows investigation and cross-platform integration. Review these records alongside the amended PG6 contracts and E1:
>
> - `tasks/2026-12-13-pg6-daemon-lifecycle.md`
> - `tasks/archive/2026-12-14-pg6-windows-native.md`
> - `tasks/archive/2026-12-14-pg6-integration-macos.md`
>
> Verify B1–B4 corrections, startup-timeout cleanup, unified lifecycle admission, diagnostic accuracy and the evidence supporting the macOS replay-test classification.
>
> Review Hermes's native Windows A/B reproduction and verification harness. Distinguish independently verified behavior from executor-reported evidence.
>
> CI run 49214536521 at implementation head `9c22713` completed 11/12. Windows failed before reaching the CLI tests, in two existing gevcard concurrency tests:
>
> - `verification_holds_under_concurrent_disjoint_writes`
> - `two_processes_store_disjoint_credentials`
>
> Investigate whether these failures are pre-existing intermittency or related to the current changes. Do not assume they are flakes merely because gev-ai source was untouched.
>
> Determine whether PG6 meets its amended contracts and identify any remaining acceptance blockers.
>
> Targeted E2 only. No production changes, no PG7, no capability profiles, no gevh integration. Stop with an independent verdict.

Evaluated revision: `c5810c9`
(`c5810c9daa1ea8afcd39304beb972e0209caac91`, exact tip of
`cli-daemon-g1` at evaluation time); implementation head
`9c22713`, the only commit between them being the I4
records commit `c5810c9` itself ([skip ci], task record
only). Basis: amended contracts L1′/L2′/L3′/L5′/L6′/L6″
above plus L2/L4/L7/L8 as written, read before the
corrective close-outs; E1's verified findings carry
forward. Method: black-box probes against the binary
built at `c5810c9` on Linux with a counting stub
provider, fake control endpoints, real process
manipulation (unreaped zombies, SIGSTOP-injected startup
stall, concurrent starts, endpoint-directory tampering),
source inspection of the full `ad049ff..9c22713` diff,
targeted suite re-runs, CI run 49214536521 job/log
inspection plus prior-run comparison, and a critical
read of `scripts/verify-pg6-windows.py`. No production
changes were made by the evaluator.

**Verdict: accept.** B1–B4 are each corrected and
verified to the extent this machine plus CI allow; the
startup-timeout cleanup, unified admission, diagnostic
classes and the macOS classification all hold. The one
red CI job is a pre-existing gevcard intermittency with
no causal path from the PG6 changes (below), not a PG6
regression. No remaining acceptance blockers. One small
diagnostic residual and several record/harness
overstatements are recorded as non-blocking; acceptance
is Jo's, and this recommendation is not acceptance or a
merge. No PG7, no capability profiles, no gevh
integration by the evaluator.

### B1–B4 corrections

- **B1 (L1′) — fixed, independently verified.** Unix
  `endpoint()` is fixed at `/tmp/gev-ai-<uid>/`; XDG and
  TMPDIR are ignored, so one canonical root maps to one
  endpoint/lock pair in every environment. Black-box:
  start under a private `XDG_RUNTIME_DIR`+`TMPDIR`, then
  status/duplicate-start/ask/stop from an environment
  without them all address the same pid; no second
  daemon; cross-environment stop actually stops it.
  `daemon_xdg_environments_share_one_daemon` passes
  locally and in both macOS CI jobs.
- **B2 (L6′) — fixed, independently verified on Linux,
  CI-verified on macOS.** `process_running` is
  termination-aware (`/proc` Z/X on Linux, `ps` state on
  macOS, `GetExitCodeProcess` STILL_ACTIVE on Windows)
  and is the one check behind stop confirmation, stale
  classification and start cleanup. The exact E1 probe
  now passes: restart over a foreground daemon whose
  parent never reaps it completes in 0.31 s with a
  replacement daemon running (E1: false 10 s timeout, no
  replacement); a SIGKILLed zombie's metadata is
  classified stale and removed by status. The macOS
  `ps` path executed for the first time in CI run
  49214536521 — `test (macos-15)` and
  `test (macos-15-intel)` both green, including the
  `#[cfg(unix)]` zombie test. The Windows exit-code leg
  is executor-reported (Hermes V5) plus code inspection;
  see the evidence split below.
- **B3 (L6″) — fixed by construction, verified.**
  Admission, shutdown claim and status are transitions/
  reads of one mutex-guarded `Lifecycle` phase; the
  permit exists only as its transition and releases
  back into the same state. Source audit found no
  admission path bypassing it (control-endpoint
  attach/cancel/status remain deliberately ungated per
  PG5; they cannot admit an execution). The unit test
  pins held-permit refusal with state unchanged,
  no-admission-after-claim, and second-claim `Already`.
  Black-box: stop refused while a gated execution held
  the permit, the execution then completed; after a raw
  shutdown claim a further ask executed nothing (zero
  additional provider requests). `process::exit` in the
  shutdown drain therefore cannot cut an admitted
  execution.
- **B4 (L2′) — cause established, correction verified
  as far as artifacts allow.** The A/B logic is sound:
  toggling only the inherit-clearing block at a fixed
  head reproduces the CI symptom (stage log stops at
  `RUN … daemon start`, no DONE, daemon alive), and the
  standalone probe ties the held write end to the
  daemon (start exits rc=0 in ~132 ms, capture EOF
  withheld until the daemon is killed; EOF ≈ exit with
  L2′ restored). That isolates inherited std handles as
  the blocking mechanism, and the code is correct API
  use (null/INVALID checks, borrowed handles not
  closed, restart covered via `daemon_start`, compile
  fix is feature-only with `Cargo.lock` untouched). The
  bounded runner drain (`de81a74`) converts any
  recurrence into a 10 s named failure. In CI at
  `9c22713` the Windows installer and lifecycle jobs are
  green; the Windows test job failed earlier, in gev-ai
  (below), so the Windows CLI suite has no CI execution
  at this head — its evidence is Hermes's native run
  (executor-reported) at code identical for Windows
  purposes. That is a record-completeness gap, not a
  correctness finding; one CI rerun would close it and
  simultaneously test the gevcard intermittency
  hypothesis, at Jo's choice.

### Startup timeout, concurrent starts, diagnostics

- **Startup-timeout cleanup (L3′(b)) — verified
  black-box**, closing the corrective close-out's
  "not directly test-covered" gap: the spawned child was
  SIGSTOPped after it wrote metadata, inside the
  readiness window; `daemon start` reported the 10 s
  readiness failure (10.6 s), the child was killed and
  reaped (pid gone, not a zombie), its metadata was
  removed, and status then reported stopped. A failed
  start leaves no child behind.
- **Concurrent starts (L3′(a)) — verified:** 15 rounds
  of 6 barrier-synchronized starts each produced exactly
  one success naming the surviving pid and five
  "already running" refusals; no "exited during
  startup", one daemon throughout.
- **Diagnostic classes (L3′(d)) — verified** against
  fake control endpoints (incompatible-version reply,
  unrecognized reply, accept-and-hold silence bounded at
  ~5.3 s) and a real pre-PG6 v7 daemon: status/stop/
  start never report these as stopped/not-running, and
  each refusal names its class. Metadata mismatch is
  flagged with the endpoint pid authoritative (L3′(c));
  `daemon.log` type checks refuse `/dev/null` and fifo
  targets without blocking, the startup-failure tail is
  bounded (8,279 bytes of stderr against a 1 MiB log,
  marker present), `daemon logs` streams the full file,
  and the `--serve-ai` help again documents proxy-env
  ownership and restart (L5′).
- **Residual (non-blocking): connect errors still
  classify as NotRunning.** `query_status` maps every
  connect failure to NotRunning, while L3′(d) reserves
  that for "no endpoint". Reproduced: with the daemon
  running and the endpoint directory's mode loosened to
  0755, status prints the headline "gev daemon:
  stopped" — mitigated by the stale-metadata note naming
  the live pid and "endpoint does not answer", but the
  headline is wrong. The same shape exists on Windows
  for pipe-busy past the 1 s wait, and for peer-uid/
  resource errors. No safety risk (nothing is signalled
  by pid; start still fails on the endpoint lock;
  restart degrades to an honest refusal), and the two
  classes decision 4 named — unresponsive and
  incompatible — are now correct, so this is recorded
  as a small residual rather than a blocker. The fix is
  one function: NotFound/ConnectionRefused →
  NotRunning, other connect errors → Unresponsive. If
  Jo reads L3′(d) strictly, that is a one-function
  corrective round; the evaluator does not require it
  for acceptance.

### macOS attach-replay classification — supported

The exclusion proof holds in code: "collected" requires
`completed && acked` and no collect frame was sent;
buffered frames never shrink, so beyond-end is
impossible; the only reachable reply is the
consumer-slot refusal PG5's one-consumer contract
mandates, and slot release is inherently asynchronous
(watcher EOF → condvar → pump clears the consumer), so
a daemon that waited would violate PG5. `raw_attach_retry`
is 10 s-bounded and gated on the exact refusal text; it
cannot mask a never-release (deadline assert), lost
events (contiguity asserted) or wrongful collection
(not retried) — only release latency, which PG5 does
not bound. The new test pins refusal-while-provably-open
plus bounded release/replay. Independently: CI run
49131814338's macOS failure matches the record exactly,
both macOS test jobs are green at `9c22713`, and the
replay test passed 30/30 locally under CPU load.
Hermes's 10/40 → 0/40 soak numbers are executor-reported,
not re-run. Two record nits: "four other attach tests"
is four call sites in one test; and the shipped
`gev --attach` client does not itself retry the
transient refusal the new protocol text describes —
a hard error with no data loss, a follow-up, not a PG6
blocker.

### Windows evidence: verified vs executor-reported

Independently verifiable from artifacts in-repo: the
diffs and code (L2′ mechanism, `process_running`,
feature-only compile fix), the harness source, and
record/commit consistency for `332799a..cc2d60c` (no
production change beyond the compile fix).
Executor-reported only, not independently inspectable:
the MSVC toolchain, the E0432 reproduction, both A/B
arms (n=1 each; `pipe_probe.py` and raw logs are not in
the repo), all native timings and suite counts, the
27/27 harness runs, console closure, and the release
size. The mechanism conclusion does not depend on the
weakest of these — the A/B design plus CI's green
Windows installer/lifecycle jobs and the code audit
carry it — but the records overstate in places, and
those sentences should not be relied on:

- "The only difference from the hanging head `b26f249`
  on the start path is the L2′ block" is false as
  written; that range changes `daemon.rs` by ~546 lines
  including several `daemon_start` hunks. The A/B
  isolation at a fixed head is the valid evidence;
  original-hang causation is inference from symptom
  identity, which is strong but is inference.
- "27/27" and "every Stage 3 behaviour verified the
  same way" overstate the harness: restart, refusal and
  exactly-once are Rust tests, not harness checks; v5's
  `OpenProcess`-still-resolves contrast is printed, not
  asserted; v4's parent-gone check can pass vacuously;
  capture EOF is asserted for stdout only; v6 shows
  DETACHED_PROCESS survival, and "exactly as clicking
  the close box" (WM_CLOSE vs CTRL_CLOSE_EVENT) is
  asserted, not established. The harness also has no
  per-probe exception isolation and no daemon cleanup
  on failure. None of this undermines the lifecycle
  behaviour; it bounds what the harness alone proves.
- `SetHandleInformation`'s return value is ignored; a
  clearing failure would silently restore the B4 hang
  with no diagnostic. The stdio-only scope of the
  mitigation (other inheritable handles still leak;
  needs `STARTUPINFOEX`) is recorded honestly and
  stands as a limitation.

### CI 49214536521 and the gevcard failures

11/12 at exact `9c22713`; the only red job is
`test (windows-latest)`, failing in the gev-ai step —
before the CLI step — in
`verification_holds_under_concurrent_disjoint_writes`
(churn thread `unwrap()` on `Err(Unavailable)`,
`gevcard.rs:1414`) and
`two_processes_store_disjoint_credentials` (child writer
failed with empty stderr, `gevcard.rs:1380`; the
assertion prints no exit status, so the child's exact
failure mode is unrecoverable from the log — a
test-diagnostics gap). Classification: **pre-existing
Windows intermittency, not PG6-related**, on evidence,
not on the untouched-source shortcut:

- No causal path exists. `ad049ff..9c22713` touches only
  `cli/`, `scripts/`, `MAP.md` and task records; no
  `ai/`, no `Cargo.lock` change, the only dependency
  change is the cli-only `Win32_System_Console` feature.
  gev-ai does not link daemon code, and workflow order
  (rrg → tui → ai → cli) means no CLI test or daemon had
  run in that job, so leaked-process/contention theories
  from PG6 are impossible.
- The mechanism is designed behaviour meeting an
  unconditional assertion: `Unavailable` is the fold for
  lock contention past the 2 s deadline (and
  rename-over-open-file failure, whose Windows retry is
  only 8×10 ms while a competitor's pre-lock ACL
  assessment runs outside the lock). The tests perform
  10+10 / 8+8 serialized puts amid ~292 parallel tests
  yet assert every put returns `Committed`. No
  lost-update or content assertion failed; sibling
  concurrency tests passed in the same suite, and both
  tests passed on ubuntu/macOS in this run.
- History: identical ai code passed the Windows ai step
  at `332799a` and `b26f249` and at PG3/PG4/PG5 heads;
  a failed-log search across 15 earlier failed/cancelled
  branch runs found no prior gevcard failure — first
  observed occurrence, consistent with low-rate
  intermittency. A Linux repeat (30/30) excludes a
  deterministic break and says nothing about Windows
  timing, and is recorded as such.

Under L8 nothing PG6 touched regressed; this is a
gevcard test-robustness item (unconditional `Committed`
assertion vs a designed contention outcome, plus child
diagnostics) for a future round, not a PG6 acceptance
blocker. The one consequence for this record is noted
under B4: the Windows CLI suite has no CI execution at
`9c22713`.

### Suites re-run by the evaluator (Linux, `c5810c9`)

- Black-box probe suite: 39 checks pass, 1 fail — the
  connect-error residual above, reproduced deliberately.
- `cargo test --test cli_pipes daemon_`: 40 passed.
  Attach filter: 5 passed. Lifecycle unit test: 1
  passed. Replay test under CPU load: 30/30.
- Full suites were not re-run; Hermes's Linux/Windows
  counts and the green ubuntu/macOS CI test jobs at
  `9c22713` cover preservation, and E1's preservation
  findings carry forward where the corrective diff does
  not reach.

### Non-blocking findings and limitations

- Connect-error classification residual (above).
- Record/harness overstatements (above); shipped
  `--attach` does not retry the transient refusal;
  instance-only metadata mismatch note names the same
  pid twice instead of the instances; module doc
  overstates "connections accepted after claim answered
  Busy" (main endpoint only); close-out overclaims
  suite coverage of concurrent shutdown.
- Stdio-only handle hygiene, log rotation deferred,
  pid-reuse and long-uptime behaviour unexercised —
  as recorded by the executors, unchanged.

Status: **awaiting Jo's acceptance** (E2 verdict:
accept; no remaining acceptance blockers). No
production changes, no merge, no PG7, no capability
profiles, no gevh integration by the evaluator.

## Closure (2026-12-14) — PG6 accepted and archived

Agent: Ether
Completed: 2026-12-14T15:41:44+08:00

**PG6 is ACCEPTED by Jojo on 2026-12-14** and this
task is closed. Hana's E2 verdict is **accept**
(`1ba77e9`, evaluated at `c5810c9`, implementation
head `9c22713`): B1–B4 each corrected and verified,
startup-timeout cleanup and unified admission hold,
diagnostic classes are accurate, and the macOS
attach-replay classification is supported. No
remaining acceptance blockers.

### The whole arc, preserved in this record

- Original implementation (contracts L1–L8):
  `089be8e` (record), `61aa8b3` + `1587e86`
  (implementation), `b26f249` (close-out).
- **E1** (Hana, `ad049ff`): not-yet — B1 XDG
  duplicate daemon, B2 zombie-parent false stop
  timeout, B3 admission/shutdown race by
  construction, B4 Windows CI hang (run
  49119687834 cancelled at the 90-minute timeout).
- **Corrective round** (Jojo's six decisions;
  amended contracts L1′/L3′/L5′/L6′/L6″/L2′):
  `cb20ae5` (contracts), `69bcd71` (implementation),
  `332799a` (close-out). CI run 49131814338 then
  exposed a Windows compile failure in the new L2′
  code (missing `Win32_System_Console` feature) —
  a build break, not a B4 recurrence.
- **Hermes's native Windows investigation**
  (record: `tasks/archive/2026-12-14-pg6-windows-native.md`,
  commits `3d2e8d3`, `de81a74`, `15462d0`, `cc2d60c`):
  the feature fix; A/B proof on native Windows that
  B4's root cause was handle inheritance — the
  detached daemon inherited the invoking command's
  capture-pipe write ends, so the CALLER blocked
  after `daemon start` had already succeeded — and
  that Ether's L2′ standard-handle clearing resolves
  exactly that; the lifecycle runner's capture-pipe
  drain bounded (10 s) so any recurrence fails fast
  naming the inherited pipe; a native verification
  harness (`scripts/verify-pg6-windows.py`, v1–v6,
  27/27), including a real console closure.
- **Cross-platform integration / macOS record**
  (record: `tasks/archive/2026-12-14-pg6-integration-macos.md`,
  commit `9c22713`, records integrated at `c5810c9`):
  the macOS ARM attach-replay failure classified
  with evidence as a test assumption, not a
  release-synchronization defect — the daemon's
  "already has an attached consumer" reply is PG5's
  documented transient answer while a closed
  consumer's EOF is still being observed; the replay
  test now attaches through the repo's existing
  bounded, refusal-gated `raw_attach_retry`, a new
  deterministic test pins the refusal plus the
  release, and the protocol text names the transient
  reply. Reproduced 10/40 under CPU load on Linux,
  0/40 after.
- **E2** (Hana, `1ba77e9`): accept, preserved in
  full above, including its evidence split
  (independently verified vs executor-reported) and
  its record/harness overstatement nits, which stand
  as recorded and are not relied on beyond what E2
  states.

### Final CI evidence

CI run **49214536521** at implementation revision
`9c22713`: attempt 1 completed 11/12 — the only red
job was `test (windows-latest)`, failing in the
gev-ai step (before any CLI test ran) in the two
gevcard concurrency tests classified by E2 as
pre-existing intermittency (see the separate record
below). **Attempt 2 is 12/12 green** (verified from
the run record at closure: all twelve jobs success,
including `test (windows-latest)`), which also
closes E2's record-completeness note — the Windows
CLI suite now has a CI execution at this head.

### Items carried forward (not PG6 blockers)

- **Credential-store test robustness — recorded
  separately** in
  `tasks/2026-12-14-gevcard-test-robustness.md`:
  the gevcard concurrency tests assert an
  unconditional `Committed` against a designed
  contention outcome (`Unavailable`), and one child
  writer's failure prints no diagnostics. A future
  gevcard round's item, per Jojo's direction; not a
  PG6 defect (E2's classification, confirmed by
  attempt 2's green Windows run).
- **Endpoint-connect diagnostic limitation —
  deferred to PG9** (Jojo's direction): E2's
  residual — `query_status` maps every connect
  failure to NotRunning, while L3′(d) reserves that
  class for "no endpoint"; with the endpoint
  directory's permissions loosened, status can print
  a "stopped" headline for a live daemon (mitigated
  by the stale-metadata note; no safety risk —
  nothing is signalled by pid). The known fix shape
  (NotFound/ConnectionRefused → NotRunning, other
  connect errors → Unresponsive) is recorded with
  the PG9 roadmap item below, not applied here.
- E2's other non-blocking notes stand as recorded
  in E2: stdio-only scope of the Windows handle
  hygiene (other inheritable handles would need
  `STARTUPINFOEX`), `SetHandleInformation`'s ignored
  return value, the shipped `--attach` client not
  retrying the transient refusal itself, log
  rotation deferred, pid-reuse and long-uptime
  behaviour unexercised.

### Roadmap after PG6

- **PG7–PG10 are preserved in the daemon roadmap
  for future development**, one milestone at a
  time, none begun. PG9 carries the deferred
  endpoint-connect diagnostic item above.
- gevh integration remains deferred until gevh is
  ready (unchanged).
- **Next development direction (Jojo, 2026-12-14):
  C1 — named configuration profiles with shared
  provider and credential infrastructure.** PG6
  closes here; C1 awaits its task brief. PG7 is
  NOT begun, and `cli-daemon-g1` is NOT merged into
  main.

Status: **done — accepted by Jojo 2026-12-14,
closed and archived.**

