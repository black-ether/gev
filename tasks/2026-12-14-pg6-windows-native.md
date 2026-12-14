# PG6 — Native Windows investigation and correction

Agent: Hermes (DeepSeek-V4.1-flash), taking over the native Windows portion
from Codex (unavailable)
Started: 2026-12-14T11:43:00+08:00
Completed: 2026-12-14T12:20:00+08:00
Base revision: `332799a`
Branch: `pg6-windows`

## Report

- Outcome: done — root cause established, compile failure fixed, the four
  hanging tests pass natively, and every Stage 3 behaviour verified on
  Windows; stopped at awaiting-evaluation.
- What changed: `cli/Cargo.toml` (the missing `Win32_System_Console`
  feature, the CI compile failure); `cli/tests/cli_pipes.rs` (the lifecycle
  runner's capture-pipe drain is now bounded, so the defect this round
  diagnosed fails fast instead of stalling a job); the new
  `scripts/verify-pg6-windows.py` harness; this record. No production
  behaviour was changed.
- How: A/B experiments on native Windows established that the hang was
  handle inheritance — the detached daemon inherited the write ends of the
  invoking command's captured stdout/stderr pipes, so the *caller* blocked
  forever after `daemon start` had already succeeded; Ether's L2'
  standard-handle correction fixes exactly that and was proven both ways;
  six probe families then verified the lifecycle on Windows, including a
  real console closure.
- Left over: nothing unverified in the Windows lifecycle path that this
  machine can exercise. CI was not submitted in this round (per the
  brief); the next round integrated these commits and submitted run
  49214536521 at `9c22713` — see
  `tasks/2026-12-14-pg6-integration-macos.md`. macOS's
  `ps`-based zombie check still has no native execution; a handle leak
  beyond stdio would need a `STARTUPINFOEX` handle list (recorded, not
  needed by the evidence); the release-size before/after comparison was
  skipped as AGENTS.md exempts a feature-flag flip.
- Binary size: not measured before → `target/release/gev.exe` 8,863,232
  bytes, Windows x86-64 (no new dependency, no large feature).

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

- [x] Native MSVC toolchain confirmed (not WSL/Linux binaries).
  - Where: `rustup show` — host/active `stable-x86_64-pc-windows-msvc`,
    rustc 1.100.0, only `x86_64-pc-windows-msvc` installed; every test
    binary cargo runs is a `.exe`.
- [x] `Win32_System_Console` feature added; native build compiles.
  - Where: `cli/Cargo.toml`, Windows `windows-sys` feature list (commit
    `3d2e8d3`).
  - Evidence: `cargo check --all-targets` in `cli/` clean, 21.9 s; the
    pre-fix error reproduced first (E0432 at `daemon.rs:1372`).
- [x] The four B4 tests run individually on native Windows, with outcomes
  and durations.
  - Where: `cli/tests/cli_pipes.rs` (unchanged tests, bounded runner).
  - Evidence: all four `ok` — 1.17 s / 0.46 s / 0.66 s / 0.46 s test time
    (6.9 s / 1.5 s / 1.5 s / 1.3 s wall, debug, binary rebuilt per run).
- [x] Root cause of the original hang established with evidence.
  - Where: this file, S2 (Experiments A and B).
  - Evidence: with L2' disabled the lifecycle test reproduces the CI
    symptom and the stage log stops at `RUN … daemon start` with no DONE
    while the daemon lives; the standalone probe shows the capture pipe
    reaches EOF only when the daemon dies (T+8.3 s) with L2' off and at
    T+150 ms with L2' on.
- [x] Stage 3 behaviours verified natively.
  - Where: `scripts/verify-pg6-windows.py` (v1–v6); the two execution
    tests named in S3.
  - Evidence: 27/27 checks passed twice (scratch harness, then the
    committed harness); console closure verified by closing a real
    console window.
- [x] Only evidence-supported corrections made; regression tests added.
  - Where: `cli/tests/cli_pipes.rs`, `daemon_cmd_env`.
  - Evidence: with L2' disabled the lifecycle test now fails in 10.26 s
    naming the inherited pipe; with L2' on it passes in 1.17 s.
- [x] Close-out recorded; corrections committed separately; stop at
  awaiting-evaluation.
  - Where: this file; commits `S1` (compile fix), `S4` (runner), `S5`
    (record + harness) on `pg6-windows`.
  - Evidence: `git log --oneline` on the branch; no push, no merge.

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

### S4 — Targeted corrections (Stage 4)

Only what the evidence supports; the accepted L1'–L8 contracts and
PG1–PG5 behaviour are untouched.

**C1 (commit `3d2e8d3`) — the build.** `cli/Cargo.toml`: add
`Win32_System_Console` to the Windows `windows-sys` feature list.
No crate entered the tree (0.61.2 was already resolved); the feature
only enables `GetStdHandle`/`STD_*_HANDLE`. Where:
`cli/Cargo.toml` (Windows-only `[target.'cfg(windows)'.dependencies]`
block).

**C2 — the runner's capture-pipe drain was unbounded.**
`daemon_cmd_env` in `cli/tests/cli_pipes.rs` waited for the child
with a 30 s deadline, then collected the pipes with
`out_rx.recv()` — no deadline at all. That is exactly where the
defect surfaced: the child had exited (so the deadline never fired),
and only the pipe stayed open, so the runner stalled for as long as
the daemon lived. The bounded runner that L2' introduced for the
express purpose of "fail fast with diagnostics instead of stalling a
90-minute job" was therefore itself the one unbounded wait left on
the Linux-only path nobody had exercised on Windows.

Fix: a `DRAIN_DEADLINE` (10 s) on each pipe's collection, and one
`diagnostics()` helper shared by both failure paths (stage log +
`daemon.log`). A missing EOF now fails the test with
`… its captured stdout never reached EOF within 10s: a detached
child inherited the write end of this capture pipe (Windows handle
inheritance, L2' / E1 B4)`.

Regression evidence (AGENTS.md: a bug fix gets a test that fails
without the fix):

| build | lifecycle test | outcome |
|---|---|---|
| L2' inherit-clearing disabled | `daemon_lifecycle_start_status_restart_stop` | **FAILED in 10.26 s** with the message above (previously: stalled for the full CI job) |
| L2' restored (this head) | the same test | **ok in 1.17 s** |

So the harness now fails fast and names the defect it guards, and
the production behaviour it guards is the one Ether's L2' correction
implements.

**Not changed, and why.** No production behaviour was altered beyond
C1: the A/B shows L2' works and that nothing else on the start/stop
path was blocking. Two limits stay recorded rather than fixed:

- The mitigation clears the inherit flag on the three *standard*
  handles. Handles that an invoking parent holds beyond stdio (a
  log pipe, a job object) would still leak into the daemon; closing
  that fully needs a `STARTUPINFOEX` handle list
  (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), which `std::process::Command`
  cannot express — a custom spawn path is a larger change than the
  evidence requires. Not observed in any invocation shape exercised.
- `daemon start` still clears those flags on its own handle table
  permanently; that is harmless because the process is one-shot.

**Added for repeatability.** `scripts/verify-pg6-windows.py`
(committed with the close-out): the Stage 3 probes as one runnable
harness with an isolated root per probe and a deterministic local
provider. Usage:
`python scripts/verify-pg6-windows.py --gev target/debug/gev.exe`
(all six probes, 27 checks, exit 0 only if all pass; `--only v6`
runs one).

### S5 — Close-out (Stage 5)

Full CLI package, native Windows, `cargo test --all` after the final
edits: **no failures**, 32 s wall with the test binaries already
built — bin 154 passed + 2 ignored; `cli_pipes` 40, `cli_ask` 11,
`cli_command` 11, `cli_delegate` 25, `cli_model` 4, `cli_recovery`
1, `cli_setup` 3, and the trailing 3-test target green. (The Windows
counts are lower than the Linux baselines for targets containing
`#[cfg(unix)]` tests — 25 Unix-socket RAW-IPC tests in `cli_pipes`
alone, plus a few in `cli_command`/`cli_delegate` — because those
tests are not compiled on Windows; nothing was skipped at run time.)

Release profile, the shape CI builds:
`cargo build --release --locked --bin gev` → exit 0, no lock-file
change needed; `target/release/gev.exe` = 8,863,232 bytes
(Windows x86-64). No before/after size comparison was taken: the
change is a feature-flag flip on a crate already in the tree plus
test-only code, which AGENTS.md's size rule exempts (new dependency
or large feature); the only newly linked symbols are two console
API imports.

Not submitted to CI in this round, per the brief; the integration round
that followed submitted run 49214536521 at `9c22713`. Not started:
PG7, capability profiles, gevh integration.

