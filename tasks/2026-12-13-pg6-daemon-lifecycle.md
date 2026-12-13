# PG6 — Daemon process lifecycle management

Agent: Ether
Started: 2026-12-13T21:46:08+08:00
Completed: 2026-12-13T22:09:55+08:00

## Report

- Outcome: done (implementation and local verification
  complete; stopped at awaiting-evaluation)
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

Status: awaiting evaluation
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

Status: **awaiting evaluation**.
