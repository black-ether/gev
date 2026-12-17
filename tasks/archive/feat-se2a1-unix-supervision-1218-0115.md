# SE2a.1 — Unix Process Supervision Foundation

## Report

- Outcome: done locally; SE2a.1 Unix supervision foundation committed. The complete Unix executor is not accepted.
- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-18 01:15:02 +0800
- Completed: 2026-12-18 02:33:02 +0800
- Base revision: `58d509850c0723bdfd28b75bdbeba5a1a21c49ba` (`shell-execution`; accepted SE1 `417337ad2e0ef5f2d8d20b71d6b0830d10c6e361` and SE1-F `64d5ddd85a09c210deaf1c73a4e54e9a22357806` are ancestors; working tree clean before edits except the new task record).
- Implementation revision: `3cadcc52b436efcc830211e358f9e0dbc4f3265d`.
- Production diff:
  - `ai/src/exec/unix.rs`: new Unix-only (`cfg(unix)`) supervision foundation with `UnixProcessSpec` and `execute_process`: explicit executable/argv/cwd/env, `fork` + async-signal-safe child `setsid`/stdio/`chdir`/`execve`, stdin EOF pipe, merged nonblocking stdout/stderr pipe, spawn handshake error pipe, monotonic deadline, `waitid(..., WNOWAIT)` leader observation, owned-group liveness enumeration, TERM -> 2 s grace -> KILL cleanup, nonblocking bounded-poll output draining and bounded final drain; output goes only to a caller callback and `ExecResult::output` remains the empty excerpt.
  - `ai/src/exec/mod.rs`: declares `#[cfg(unix)] pub mod unix;` and updates the module overview to distinguish SE1's mock from this unwired foundation.
  - `ai/Cargo.toml`, `ai/Cargo.lock`, `cli/Cargo.lock`, `tui/Cargo.lock`: adds the one authorised dependency edge `libc = "=0.2.191"` under `[target.'cfg(unix)'.dependencies]`; no new crate/version.
  - `ai/tests/se2a1_unix.rs`, `ai/tests/se2a1_unix_probes.rs`, `ai/tests/se2a1_unix_reclamation.rs`: controlled fixtures and platform probes (Unix-gated).
  - No Session, collector, redaction, shell capability, CLI/editor/daemon, protocol, spill, Windows-executor, or unrelated changes.
- Platform probe results (Linux Debian WSL 6.6.87.2-microsoft-standard-WSL2, recorded before probes and run before implementation; equivalent assertions are retained in `ai/tests/se2a1_unix_probes.rs` for Linux and macOS CI):
  - `setsid`: child `sid == pgid == pid` (exit 0); a process-group leader calling `setsid()` fails `EPERM` (exit 0).
  - `waitid` + `WNOWAIT`: observed exit without reaping (`si_code=CLD_EXITED=1`, `si_status=7`), zombie still answers `kill(pid,0)==0`, repeated `waitid` still reports it, `waitpid` reaps exact code 7, subsequent `waitid` returns `ECHILD` (errno 10); signalled child gives `CLD_KILLED=2`, `si_status=SIGKILL=9`.
  - Group signaling while leader unreaped: same-group descendant remained in group; `kill(-pgid,0)` and `kill(-pgid,SIGTERM)` returned 0 while leader was a zombie; TERM reached and removed the descendant; after reaping, `kill(-oldpgid,0)` gave `ESRCH` (errno 3). Zombie-only group also answers `kill(-pgid,0)==0` and `kill(-pgid,SIGTERM)==0` until reap, then `ESRCH` — so group liveness cannot be inferred from `kill(-pgid,0)` while a zombie leader exists.
  - Nonblocking pipe + bounded `poll`: empty pipe 50 ms poll returned 0 in 51 ms; empty nonblocking read `EAGAIN/EWOULDBLOCK` (errno 11); fill capacity 65536 bytes then write `EAGAIN`; full pipe `POLLIN`; drain complete; interrupted poll `EINTR` (errno 4) after 50 ms; closed write end `POLLHUP` (0x10) then EOF read 0.
  - Stopped process/errno: `waitid(WSTOPPED|WNOWAIT)` reports `CLD_STOPPED=5`, `si_status=SIGSTOP=19`; `WEXITED` alone does not report the stop; `SIGTERM` remains pending while stopped until `SIGCONT`, then reports `CLD_KILLED`/15; `SIGKILL` terminates a stopped process directly with `CLD_KILLED`/9; absent pid/group gives `ESRCH` (errno 3).
  - Probe F (group liveness enumeration): zombie-only group has 0 live members; leader zombie + live descendant has 1; stopped descendant (`state=T`) has 1; after group `SIGKILL` and leader reap the descendant is gone. A disposable first attempt hung on `waitid(P_PID, grandchild, WSTOPPED...)` (`ECHILD` for non-child); it was killed and cleaned before rerunning.
- Process identity and ownership mechanism: `fork` child becomes session/process-group leader with `setsid`; recorded `OwnedProcess { leader_pid }` is pid == pgid == sid after setsid. Leader is observed with `waitid(P_PID, ..., WEXITED|WNOWAIT|WNOHANG)`, kept unreaped while the group is signaled, and only reaped after group cleanup/confirmation; no signal is sent after `waitpid`. Pre-exec child work uses only async-signal-safe libc calls on prebuilt C strings; env is passed exactly via `execve`, cwd via `chdir`, stdin is an EOF pipe, stdout/stderr are one merged pipe, no PTY/persistent shell. Spawn failure is reported through a CLOEXEC error pipe before `execve` (provably never ran).
- Terminal outcome precedence: (1) cancellation already set before spawn/fork preparation -> `Cancelled` with no process; (2) fork/pre-exec failure observed before a running condition -> `SpawnFailed`; (3) observed natural leader exit (`Exited`/`Signalled`) wins over cancellation/timeout in the same loop iteration; (4) explicit cancellation wins over timeout for a still-running leader; (5) monotonic deadline expiry -> `TimedOut`; (6) malformed handshake / `waitid` / `poll` / output-read / unable to establish process state -> `Uncertain`; (7) timeout/cancel cleanup never rewrites the cause to `Signalled`; only a natural leader exit yields `Signalled`. Existing `ExecResult` taxonomy preserved; no automatic retries.
- Cleanup and reclamation bounds: `SUPERVISOR_POLL_SLICE=10 ms` (responsiveness with silent/endless output), `TERM_GRACE=2 s` agreed TERM->KILL grace, `KILL_SETTLE_BOUND=500 ms` post-KILL group confirmation, `FINAL_DRAIN_BOUND=100 ms` and `FINAL_DRAIN_MAX_BYTES=1 MiB` post-cleanup drain cap, `OUTPUT_READ_CHUNK=8 KiB` x 16 reads (128 KiB) per loop turn. Group liveness explicitly excludes the unreaped zombie leader and enumerated zombies, is not inferred from pipe EOF or leader exit alone, and owns descendant closure (including stopped/TERM-ignoring descendants and closed-pipe descendants). Limitations documented in module docs: deliberately escaped descendants may survive, abrupt host death may orphan processes, and this is not filesystem/security sandboxing. Reader is the supervisor thread itself with nonblocking fd + bounded `poll`; no detached reader thread; all owned fds closed before return.
- Deterministic test results (Debian WSL, final code, all exit 0):
  - `cargo test --manifest-path ai/Cargo.toml --test se2a1_unix --test se2a1_unix_probes --test se2a1_unix_reclamation -- --nocapture`: `se2a1_unix` 13 passed, `se2a1_unix_probes` 5 passed, `se2a1_unix_reclamation` 1 passed; 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --all-targets`: 470 passed, 0 failed, 1 ignored (`se1_collector_perf` release probe); lib 367, ai_client 12, ai_host_proof 5, ai_real_provider 2, ai_session 16, ai_stored 3, c1_downgrade_gate 1, se1_collector_memory 1, se1_shell 44, new suites 19.
  - Four standalone Windows checks (`cargo check --manifest-path Cargo.toml|ai/Cargo.toml|cli/Cargo.toml|tui/Cargo.toml --all-targets`) each exit 0 (Windows compile unaffected; Unix module/test files cfg-gated).
  - Native Linux release builds (`cargo build --release --locked` for root, `cli/Cargo.toml`, `tui/Cargo.toml`) exit 0; `cargo tree -p gev-ai` forbidden-crate boundary check exit 0.
  - Coverage: successful execution/Exited(0)/Exited(7)/Signalled, exact env/cwd/stdin EOF/merged stderr, invalid executable/cwd, pre-spawn cancellation, runtime cancellation (process observed running), timeout, silent long run, closed-pipe background descendant, pipe-retaining descendant, TERM-ignoring descendant, stopped descendant, timeout/cancel descendant cleanup, output saturation 8 MiB without deadlock with bounded consumer, escaped setsid process retaining pipe returns bounded with independent fixture cleanup, repeated descriptor/thread baseline test. Platform probes are separate and cover the Linux mechanisms above + macOS-equivalent assertions.
- Resource reclamation measurements: repeated-execution test (12 iterations each success + spawn failure + timeout + pre-cancel, separate process) returned descriptors `4 -> 4` and threads `2 -> 2` (`SE2a.1 reclamation: fds before=4 after=4; threads before=2 after=2`, final run); escaped pipe holder returned within the 100 ms final-drain bound without a reader thread. Linux WSL release binary sizes (same commands/platform that CI uses, baseline measured before edits): rrg `44,469,064 -> 44,469,064` (`0`), gev `13,306,592 -> 13,318,440` (`+11,848`, `+0.089%`), gev-editor `55,966,800 -> 55,981,976` (`+15,176`, `+0.027%`).
- CI reference: run `50127292600` (workflow `test`) at `3cadcc52b436efcc830211e358f9e0dbc4f3265d` — submitted/queued, not polled (https://github.com/black-ether/gev/actions/runs/50127292600).
- Unverified platform behavior: macOS probes/compilation and macOS group-enumeration behavior (`proc_listpgrppids` + `proc_pidinfo(PROC_PIDTBSDINFO)`) are not locally runnable and remain unverified until CI runs on macos-15/macos-15-intel; Linux results are not claimed for macOS. CI status is not polled.
- Left over / remaining work: SE2a.2 shell discovery/shell-specific transport and wrapping explicit `UnixProcessSpec` in the shell invocation contract; SE2a.3 integration of the accepted `BoundedCollector`/redaction/progress snapshots and `ExecResult` output accounting + `ShellExecutor`/Session wiring, then full Unix executor acceptance. macOS CI status pending (not polled). No Windows executor, Session lifecycle, collector/redaction redesign, shell capability, CLI/editor/daemon enablement, protocol, or spill work.


## Original prompt

# SE2a.1 — Unix Process Supervision Foundation

before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else

## Starting context

Repository:
`C:\Users\ncode\scripts\gev`

Branch: `shell-execution`

Accepted SE1:
`417337ad2e0ef5f2d8d20b71d6b0830d10c6e361`

Accepted SE1-F:
`64d5ddd85a09c210deaf1c73a4e54e9a22357806`

Last reported documentation tail:
`58d509850c0723bdfd28b75bdbeba5a1a21c49ba`

Relevant repository-relative task records:

- `tasks/archive/fix-se1-c4-1217-2012.md`
- `tasks/archive/feat-se1-f-capabilities-1217-2203.md`

Verify the actual repository state before editing.

Inspect the accepted executor contract directly in:

- `ai/src/exec/mod.rs`
- `ai/src/exec/collector.rs`
- `ai/src/exec/mock.rs`

Inspect Session integration only as necessary to understand ownership and cancellation obligations.

Do not enumerate historical task archives or search the wider filesystem.

## Objective

Implement and verify the Unix-native process supervision primitives needed by SE2a.

This is the first implementation slice of the Unix executor, not full SE2a completion.

Focus on process ownership, termination, timeout, cancellation, output draining and actual resource reclamation.

Use explicitly supplied executable paths, arguments, working directories and prepared environments for this slice.

Shell discovery, shell-specific transport and final collector integration follow separately.

## 1. Platform evidence before implementation

Run small disposable Linux probes establishing:

- `setsid` behavior.
- Leader-exit detection using `waitid` with `WNOWAIT`.
- Process-group signaling while the leader remains unreaped.
- Nonblocking pipe reads and bounded `poll`.
- Relevant errno handling and stopped-process behavior.

Record the intended probes before running them.

Establish equivalent macOS probe coverage for CI. Do not claim macOS behavior verified from Linux results.

If a governing mechanism is unsupported, report the concrete platform evidence rather than improvising a different ownership model.

## 2. Process creation and ownership

Implement Unix-specific process supervision inside the existing execution module.

Requirements:

- Create a new session/process group using `setsid`.
- Keep pre-exec operations minimal and async-signal-safe.
- Record the owned process identity.
- Apply the prepared environment exactly, clearing implicit inheritance.
- Apply the supplied working directory.
- Connect stdin to EOF.
- Merge stdout and stderr into one pipe.
- Do not introduce PTYs or persistent shell state.

Cancellation before spawn must prevent execution.

A cancellation observed after successful spawn must not be represented as proof that nothing ran.

## 3. Supervision and terminal outcomes

The supervisor must remain responsive independently of output availability.

Use a monotonic deadline.

Observe:

- Normal process exit.
- Nonzero exit.
- Signal termination.
- Explicit cancellation.
- Timeout.
- Spawn failure.
- Uncertain process state.

Define and document deterministic precedence for competing terminal observations.

Preserve the existing ExecResult outcome taxonomy. Do not introduce automatic retries.

## 4. Descendant cleanup

Normal leader exit does not release process-group ownership.

Terminate remaining owned descendants on normal completion, cancellation and timeout.

Use the agreed TERM → bounded two-second grace → KILL sequence as applicable.

Detect leader exit without premature reaping.

Never signal a recycled process identity after reaping.

Handle stopped processes and relevant errno cases honestly.

Do not treat pipe EOF or leader exit alone as proof that all owned descendants are gone.

Document the established Unix limitations:

- Deliberately escaped descendants may survive.
- Abrupt host death may leave orphaned processes.
- This is supervision, not filesystem or security sandboxing.

## 5. Output reader reclamation

Implement a demonstrably interruptible reader strategy using nonblocking descriptors and bounded polling, or a proven equivalent.

The supervisor must never block indefinitely waiting for output.

After process cleanup, permit a bounded final drain.

An escaped process retaining a pipe must not prevent the executor from returning.

Prove actual resource reclamation. A detached, permanently blocked reader thread is not an acceptable solution.

Pin the reader-reclamation and final-drain bounds and record their rationale.

Do not create a second retention or redaction implementation. Final integration with the accepted collector belongs to SE2a.3.

Test-only output consumers must remain bounded.

## 6. Required tests

Use controlled local fixtures without real AI providers.

Cover:

- Successful execution and native exit codes.
- Invalid executable and working directory.
- Cancellation before spawn.
- Cancellation during execution.
- Timeout.
- Normal leader exit with a remaining background descendant.
- Descendant ignoring TERM.
- Stopped descendants.
- Output saturation without deadlock.
- Silent long-running command.
- Descendant retaining the output pipe.
- Escaped process retaining the output pipe.
- Repeated executions with descriptor and thread counts returning to baseline.

Tests involving deliberately escaped processes must include independent fixture cleanup so the tests themselves do not leave orphan processes.

Verify that the supervisor does not return while an owned reader remains permanently blocked.

## Dependencies

The existing SE0 specification authorizes one dependency edge:

`libc = "=0.2.191"` under `cfg(unix)` in gev-ai.

This crate is already present in the repository's dependency graph.

No new crates.

Follow repository requirements for dependency and binary-size evidence.

## Verification

Use Debian WSL or another native Linux environment for local Unix tests.

Run focused platform tests and affected AI regressions.

Verify all four standalone Cargo packages compile individually:

- Root Cargo.toml
- ai/Cargo.toml
- cli/Cargo.toml
- tui/Cargo.toml

Verify Windows compilation remains unaffected by Unix-specific additions.

Submit CI covering macOS and Linux. Record the exact run reference and stop polling.

## Constraints

- No Session lifecycle redesign.
- No collector or redaction redesign.
- No shell capability changes.
- No shell discovery or PowerShell transport work.
- No CLI/editor/daemon execution enablement.
- No new daemon protocol.
- No spill artifacts.
- No Windows executor implementation.
- No unrelated refactoring.
- PowerPath remains on hold.

If the accepted execution contract appears insufficient, report the precise mismatch before changing it.

## Completion

Commit the Unix supervision foundation and create the Flowork task record.

Report:

1. Exact implementation revision.
2. Platform probe results.
3. Process identity and ownership mechanism.
4. Terminal outcome precedence.
5. Cleanup and reclamation bounds.
6. Deterministic test results and exit codes.
7. Resource reclamation measurements.
8. CI reference and unverified platform behavior.
9. Remaining work for SE2a.2 and SE2a.3.

Do not mark the complete Unix executor accepted.

Stop after SE2a.1.

## Requirements checklist

- [x] Record intended platform probes before running them
- [x] Run Linux probes (`setsid`, `waitid`+`WNOWAIT`, group signaling while unreaped, nonblocking pipe + bounded poll, errno/stopped)
- [x] Establish equivalent macOS probe coverage for CI
- [x] Create supervision module/process creation via `setsid`, async-signal-safe pre-exec, env exact, cwd, stdin EOF, merged stdout/stderr pipe, no PTY
- [x] Cancellation before spawn prevents execution
- [x] Supervision with monotonic deadline and terminal outcome precedence
- [x] Descendant cleanup TERM -> 2s grace -> KILL, leader-exit without premature reap, no post-reap signaling
- [x] Interruptible nonblocking bounded polling output reader and bounded final drain, actual reclamation
- [x] Required tests with controlled fixtures (incl. escaped process fixture cleanup)
- [x] Dependency `libc = "=0.2.191"` under cfg(unix), no new crates, dependency/binary-size evidence
- [x] Focused Linux tests + affected AI regressions
- [x] All four packages compile individually
- [x] Windows compilation unaffected
- [x] Submit CI for macOS and Linux, record run reference
- [x] Commit and archive task record with report

## Plan / log

- Start recorded before repository inspection (2026-12-18 01:15:02 +0800).
- Intended platform probes (recorded before running them; Linux disposable probes locally, equivalent assertions retained as `cfg(unix)` CI test coverage for macOS):
  - A. `setsid`: fork child, call `setsid()`, verify `sid == pid` and `pgid == pid`; verify a process-group leader gets `EPERM` from `setsid()`.
  - B. `waitid` + `WNOWAIT`: child exits with code; `waitid(P_PID, pid, ..., WEXITED|WNOWAIT|WNOHANG)` observes exit without reaping; zombie remains waitable; final `waitpid` reaps exact status; subsequent `waitid` yields `ECHILD`; verify `si_code` for exit/signal.
  - C. Process-group signaling while leader unreaped: child creates own session and spawns a same-group descendant; after leader exits observe with `WNOWAIT`; verify group `kill(-pgid, 0)` and `kill(-pgid, SIGTERM/SIGKILL)` behavior while leader is a zombie, whether zombie-only group reports `ESRCH`, whether signal reaches descendant, and group disappearance after reap.
  - D. Nonblocking pipe + bounded `poll`: set read end `O_NONBLOCK`; child fills pipe beyond capacity; parent `poll(POLLIN)` with short timeout and reads; empty pipe `poll` times out with 0; verify `EAGAIN`/`EWOULDBLOCK`, `EINTR` handling, `POLLHUP`, and bounded poll behavior.
  - E. Stopped-process/errno behavior: child stops itself (`SIGSTOP`); verify `waitid` with `WSTOPPED|WNOWAIT|WNOHANG`; verify `SIGTERM` queued while stopped does not terminate until `SIGCONT`; verify `SIGKILL` terminates a stopped process; verify `ESRCH` on absent pid/group and stopped `waitid` status.
  - F. Owned-group liveness enumeration while leader is an unreaped zombie: verify Linux `/proc` scan distinguishes zombie-only group (0 live members) from live descendant and stopped descendant (1 live member) while `kill(-pgid,0)` still succeeds due the zombie; macOS equivalent (`proc_listpgrppids` + `proc_pidinfo(PROC_PIDTBSDINFO)` status filtering) retained in the `cfg(unix)` CI test. (A disposable first attempt hung because `waitid(P_PID, grandchild, WSTOPPED...)` returns `ECHILD` for a non-child descendant; the probe was killed and its test process cleaned up before rerunning without waiting on the grandchild.)
- Probes A-E and F run on Linux after recording; results above. Probe assertions were also added as `ai/tests/se2a1_unix_probes.rs` for Linux/macOS CI.
- Implemented `exec::unix`, gated `cfg(unix)`, added the `libc = "=0.2.191"` edge, lock updates, tests, and verification. Baseline release sizes measured before edits; final release sizes measured after. Full AI suite and final focused tests passed on Linux WSL; Windows checks passed; CI pending after commit/push.
