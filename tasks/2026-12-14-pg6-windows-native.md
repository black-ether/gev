# PG6 — Native Windows investigation and correction

Agent: Hermes (DeepSeek-V4.1-flash), taking over the native Windows portion
from Codex (unavailable)
Started: 2026-12-14T11:43:00+08:00
Completed: <pending>
Base revision: `332799a`
Branch: `pg6-windows`

## Report

<filled at close-out>

## Prompt (Jojo, 2026-12-14, verbatim)

> # PG6 — Native Windows investigation and correction
>
> You are taking over the native Windows portion of PG6 because Codex is unavailable.
>
> Base revision: `332799a`
> Working branch: `pg6-windows`
>
> Read AGENTS.md, MAP.md and `tasks/2026-12-13-pg6-daemon-lifecycle.md`, including Hana's evaluation and Ether's corrective close-out.
>
> ## Objective
>
> Establish and resolve the actual cause of the Windows daemon lifecycle failure.
>
> This is investigation-first, with permission to implement narrowly scoped corrections supported by evidence.
>
> ## Stage 1 — Environment and compilation
>
> Confirm that you are building and executing native Windows binaries using the Windows MSVC Rust toolchain, not Linux binaries under WSL.
>
> CI run 49131814338 failed all three Windows jobs because `cli/src/daemon.rs:1372` imports `windows_sys::Win32::System::Console` without the corresponding `Win32_System_Console` feature in `cli/Cargo.toml`.
>
> Correct this compilation failure and verify the native build.
>
> ## Stage 2 — Investigate the original hang
>
> Run these tests individually:
>
> - `daemon_lifecycle_start_status_restart_stop`
> - `daemon_stale_metadata_is_reported_and_removed`
> - `daemon_status_and_stop_refusal_while_busy`
> - `daemon_stop_with_retained_session_ends_its_log_exactly_once`
>
> Use the existing bounded test runner and stage diagnostics.
>
> Determine whether Ether's standard-handle inheritance correction resolves the original hang.
>
> If a test fails, identify the actual blocking operation before modifying production code.
>
> Do not repeatedly rerun hanging tests without collecting new evidence.
>
> ## Stage 3 — Native verification
>
> Verify:
>
> - Startup from a parent capturing stdout/stderr through pipes.
> - Background process independence.
> - Named-pipe readiness and shutdown.
> - Duplicate-start prevention.
> - Stop/restart and terminated-process detection.
> - Active-execution shutdown refusal.
> - Exactly-once session log termination.
> - Actual console closure survival.
>
> For console closure, prepare a manual test for Jojo if human interaction is required. Do not terminate your own controlling terminal or unrelated user processes.
>
> Use isolated configuration roots and a deterministic local provider where possible. Do not modify the user's installed gev, configuration or credentials.
>
> ## Stage 4 — Targeted corrections
>
> Make only evidence-supported corrections required for PG6 Windows behavior.
>
> Preserve all accepted PG1–PG5 behavior and the amended PG6 lifecycle contracts.
>
> Add regression tests where applicable.
>
> ## Stage 5 — Close-out
>
> Record:
>
> - Root cause and supporting evidence.
> - Changes and implementation locations.
> - Test commands, outcomes and durations.
> - Remaining unverified behavior.
> - Manual verification instructions, if required.
>
> Commit major corrections separately to the local `pg6-windows` branch.
>
> Do not push, merge or submit remote CI. Do not begin PG7, capability profiles or gevh integration.
>
> Stop at awaiting-evaluation.

## Checklist of requirements

- [ ] Native MSVC toolchain confirmed (not WSL/Linux binaries).
- [ ] `Win32_System_Console` feature added; native build compiles.
- [ ] The four B4 tests run individually on native Windows, with outcomes and durations.
- [ ] Root cause of the original hang established with evidence (not assumption).
- [ ] Stage 3 behaviours verified natively.
- [ ] Only evidence-supported corrections made; regression tests added.
- [ ] Close-out recorded; corrections committed separately; stop at awaiting-evaluation.

## Plan

- S1: Toolchain and compile fix (`cli/Cargo.toml`).
- S2: Run the four tests native; A/B the two suspected paths to establish the
  blocking operation.
- S3: Native verification probes (pipes, independence, duplicates, terminated
  process detection, console closure).
- S4: Narrow corrections + regression tests.
- S5: Close-out, commits, stop.

## Log

### S1 — Toolchain and compilation (Stage 1)

- Toolchain: `rustup show` reports host and active toolchain
  `stable-x86_64-pc-windows-msvc`, `rustc 1.100.0`, installed
  targets `x86_64-pc-windows-msvc` only; `cargo` runs from
  `C:\Users\ncode\...`, not WSL. Builds and test executables are
  native PE binaries (the test binaries cargo runs are `.exe` under
  `target\debug\build\gev-cli\...`).
- The reported failure reproduces exactly: `cargo check --all-targets`
  in `cli/` → `error[E0432]: unresolved import
  windows_sys::Win32::System::Console` at `cli/src/daemon.rs:1372`
  ("could not find `Console` in `System` … found an item that was
  configured out").
- Fix: `cli/Cargo.toml` — added `Win32_System_Console` to the
  Windows-only `windows-sys` feature list (the crate was already in
  the resolved closure at 0.61; the feature enables the API surface
  `GetStdHandle`/`STD_*_HANDLE`, which `daemon start` needs to clear
  the inherit flag on its own standard handles, L2').
- `cargo check --all-targets` then finishes clean (21.9 s, no errors).

### S2 — The original hang (Stage 2)

Tests, native Windows, run individually (debug profile; the `gev`
binary is rebuilt by each invocation):

| test | result | test time | wall |
|---|---|---|---|
| `daemon_lifecycle_start_status_restart_stop` | ok | 1.17 s | 6.9 s |
| `daemon_stale_metadata_is_reported_and_removed` | ok | 0.46 s | 1.5 s |
| `daemon_status_and_stop_refusal_while_busy` | ok | 0.66 s | 1.5 s |
| `daemon_stop_with_retained_session_ends_its_log_exactly_once` | ok | 0.46 s | 1.3 s |

All four pass on native Windows, so Ether's L2' standard-handle
correction does resolve the failures. Establishing *that it is the
cause* (not merely that the tests now pass) required two experiments.

**Experiment A — reproduce the old behaviour.** The only difference
between this head and the hanging CI head (`b26f249`) on the
start path is the L2' inherit-clearing block, so it was disabled
in place (`#[cfg(windows)]` → `#[cfg(all(windows, any()))]`,
`cli/src/daemon.rs`), the tree rebuilt, and the lifecycle test run
under an external 90 s timeout:

- Result: `test daemon_lifecycle_start_status_restart_stop has been
  running for over 60 seconds` — the exact CI symptom — killed at
  90 s.
- The fixture's stage log (`daemon-test-stages.log`) reads
  `RUN gev ["daemon","status"]` → `DONE … Some(1) in 55 ms`,
  `RUN gev ["daemon","stop"]` → `DONE … Some(1) in 47 ms`,
  `RUN gev ["daemon","start"]` and **no DONE line**.
- No daemon.test deadline fired, i.e. the runner was not waiting on
  the child: it had already exited.
- The `gev.exe` daemon the start command had launched (pid 34252,
  metadata present, `daemon.log` empty) was still alive.
- Blocking operation identified: `Command::output`-shaped capture —
  the test's `read_to_end` on the `daemon start` stdout pipe never
  reaches EOF, because the detached daemon holds the write end.

**Experiment B — tie the pipe to the daemon, without the Rust
harness.** A standalone probe (`pipe_probe.py`, Python) reproduces
the CI shape: probe → `gev daemon start` (stdout/stderr = pipes) →
`gev --serve-ai` (detached), and times three instants: the start
command's exit, the capture pipe's EOF, and (only to test the link)
the daemon's death.

| build | start command | pipe EOF | verdict |
|---|---|---|---|
| L2' disabled | exits rc=0 at T+132 ms | never within 8 s; EOF at T+8.3 s, *immediately after the daemon was killed* | the daemon held the write end |
| L2' restored | exits rc=0 at T+153 ms | T+150.7 ms, daemon still running | no inheritance |

Conclusion (root cause): on Windows a child inherits every
inheritable handle of the process that creates it, so a detached
daemon launched by `daemon start` inherited the write ends of the
start process's captured stdout/stderr pipes. The command itself
completed in ~150 ms; the *caller's* read-for-exit then blocked for
as long as the daemon lived, which in CI is forever — four tests
"running for over 60 seconds", job cancelled at 90 minutes. That also
explains the observed split exactly: the four hanging tests are the
ones that start a background daemon, and the two PG6 tests that
passed (`daemon_foreground_writes_metadata_and_answers_status`,
`daemon_start_failure_is_reported_not_success`) never spawn one
detached. L6' (`process_running` via `GetExitCodeProcess`) and the
named-pipe loops are *not* implicated: no test deadline fired (so the
runner was not waiting on any child), and every pipe operation in the
stage log completed in tens of milliseconds.

Both experiments were reverted; `git diff` on `cli/src/daemon.rs` is
empty at this head.

### S3 — Native verification (Stage 3)

Harness committed as `scripts/verify-pg6-windows.py` (isolated roots
under `%TEMP%`, deterministic local provider, one `gev.exe` argument).
Each check was executed natively; all 27 checks passed. Highlights:

- **V1 Capturing parent.** `daemon start` exits rc=0 at 142 ms while
  its capture pipes reach EOF at 140 ms and the daemon keeps running;
  both named pipes exist (`gev-ai-<logon-SID>-<key>`); a raw
  length-prefixed status frame over the control pipe answers with
  `pid`, 16-char `instance`, `version: 7`, the `\\?\`-canonical
  config root and `busy: false`; `daemon stop` takes 235 ms, after
  which the process is gone, `daemon.json` removed and both pipes
  gone.
- **V2 Named-pipe shutdown.** A raw `{"version":7,"daemon_shutdown":true}`
  frame (no CLI in the path) is answered
  `{"daemon_shutdown":"accepted","retained_sessions":0,"uncollected_executions":0}`;
  the daemon exits, metadata and pipes are removed, and
  `gev: AI daemon stopped …` is in `daemon.log`.
- **V3 Duplicates / isolation.** Second `daemon start` on the same
  root: rc=1, `already running`, pid unchanged. A second
  `GEV_CONFIG_DIR` runs its own daemon; stopping it leaves the first
  answering (verified by raw frame).
- **V4 Independence.** Launcher exited; after 5 s the daemon still
  reports `uptime_secs: 5`, its recorded parent pid is dead, and a
  `--backend daemon` ask returns the stub's exact answer.
- **V5 Terminated-process detection (L6').** A foreground
  `gev --serve-ai` is force-killed while its parent keeps the handle
  (never reaped): `status` reports `stopped` and removes the stale
  metadata; `stop` reports `not running`. Measured in the same run:
  `OpenProcess` alone *does* still resolve the dead pid — the
  pre-L6' existence criterion would have reported it running.
- **V6 Console closure (no CI test does this anywhere).** The daemon
  is started from a batch file in a **separate real console**
  (`CREATE_NEW_CONSOLE`); the console window is then closed
  (graceful `taskkill`, i.e. WM_CLOSE, as clicking the close box
  does), taking its shell with it. The daemon survives, `status`
  from a fresh console reports it running with the same pid, and it
  answers an ask. No human interaction was needed, so no manual test
  is required for this item.

Active-execution shutdown refusal and exactly-once session-log
termination are covered natively by
`daemon_status_and_stop_refusal_while_busy` and
`daemon_stop_with_retained_session_ends_its_log_exactly_once` (both
green above); stop/restart by the lifecycle test.
