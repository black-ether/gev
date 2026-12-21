# exp — SE2-H2a native Windows console behavior probes

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21T21:39+08:00 (2026-12-21T13:39Z)
- Completed: 2026-12-21T21:47+08:00 (2026-12-21T13:47Z)

## Original prompt

# SE2-H2a — Native Windows Console Behavior Probes

Branch: `feat/se2-host-safety`

Required starting revision:
`1f1fa1a1e010fc4553c9e25d5a8e843f26d6027f`

H1a, H1b, H1b-R1 and H1c are accepted at the checkpoint level.

This assignment authorizes H2a only.

## Required context

Read:

- `MAP.md`.
- Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md`, particularly H2.
"C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
- `tasks/archive/feat-se2-h1c-launcher-1221-2121.md`.
- Current restricted launcher implementation.
- Relevant Windows executor creation and cancellation code.

Verify the starting revision and clean worktree.

## Objective

Establish native Windows console behavior before selecting or changing production creation flags.

`CREATE_NO_WINDOW` is a candidate, not a predetermined decision.

## H2a.1 — Native probe fixtures

Create small test-only console-subsystem and GUI-subsystem helpers.

Compare:

- Existing parent-console creation behavior.
- Candidate hidden creation using CREATE_NO_WINDOW.
- Existing detached creation behavior as a test-only reference where relevant.

Exercise both console and GUI parent processes.

Record structured observations for:

- GetConsoleWindow.
- Console input/output code pages.
- GetConsoleMode.
- Opening CONIN$ and CONOUT$.
- Explicit stdin/stdout/stderr pipe behavior.
- Output completeness and EOF.
- Console control-event behavior where deterministically testable.

Use the existing restricted launcher and executor mechanisms wherever appropriate. Do not build a parallel production launcher.

## H2a.2 — Actual shell compatibility

Verify candidate hidden behavior with the supported native shell paths:

- Git Bash.
- PowerShell 7.

Check command execution, output capture, exit status, timeout and explicit executor cancellation.

Distinguish console control-event delivery from executor cancellation through its existing Job Object mechanism.

Do not modify accepted executor ownership, supervision or cancellation semantics.

## H2a.3 — Manual desktop verification

Prepare a short manual verification procedure for the owner covering:

- Console parent and GUI parent.
- Ordinary Windows Console Host.
- Windows Terminal as default terminal.
- Whether an unwanted window appears.
- Whether interactive extension stdio remains usable.
- Interactive Ctrl+C and Ctrl+Break behavior where applicable.

Provide exact commands, expected observations and a compact result template.

Automate everything that does not require a human observing the desktop.

Do not build screenshot automation, desktop automation or terminal emulation.

If manual verification remains outstanding, stop and report it explicitly. Do not substitute headless test success for visual evidence.

## H2a.4 — Policy recommendation

Based on the observations, recommend the smallest production console policy for:

- Windows shell executor.
- rrg outline.
- Interactive extension dispatch.

Identify any shell-specific or parent-specific differences.

Preserve rrg stderr capture and concurrent draining.

If the evidence is incomplete, identify which decision remains conditional.

## Boundaries

- No production console flag changes.
- No H2b implementation.
- No caller migration beyond completed H1.
- No executor ownership or custody changes.
- No daemon/editor migration.
- No new dependencies.
- No full CI.
- No merge into shell-execution.

## Workflow

Initial active-run budget: 10–20 minutes, excluding compilation and manual desktop verification.

Use small, bounded native fixtures.

Run targeted tests and affected compilation checks.

Commit and push test-only fixtures, findings and the archived task record.

## Closeout

Report:

- Exact starting and resulting revisions.
- Probe implementation and commands.
- Native observation matrix.
- Actual Git Bash and PowerShell compatibility results.
- Exact test results.
- Manual desktop verification instructions.
- Recommended production flags and supporting evidence.
- Missing evidence or unresolved differences.
- Implementation and verification time.

Stop at H2a awaiting review. Do not begin H2b.

## Requirements checklist

- [x] Verify starting revision and clean worktree
- [x] Read required context (`MAP.md`, revised plan, H1c record, launcher/executor code)
- [x] H2a.1 native console/GUI probe fixtures with structured observations
- [x] H2a.2 Git Bash + PowerShell 7 compatibility, cancellation vs control events
- [x] H2a.3 manual desktop verification procedure + automation of headless checks
- [x] H2a.4 console policy recommendation with gaps called out
- [x] Targeted tests/compilation, formatting, detector, commit and push, archive task record
- [ ] Manual desktop observations by owner (outstanding; see procedure and result template)

## Report

- Outcome: done for H2a automated probes, shell compatibility and policy recommendation at checkpoint; awaiting review. Manual desktop verification remains outstanding and is not substituted by headless success. H2b not begun, no production console flags changed, no merge.
- Starting revision: `1f1fa1a1e010fc4553c9e25d5a8e843f26d6027f` on `feat/se2-host-safety`, clean worktree verified before work.
- Resulting revision: this closing commit on `feat/se2-host-safety` (parent `1f1fa1a1e010fc4553c9e25d5a8e843f26d6027f`); exact hash is reported in the final reply.
- What changed (test-only/verification only):
  - `ai/tests/fixtures/h2a/{probe_common,probe_console,probe_gui_parent}.rs`: standalone console-subsystem probe/parent and GUI-subsystem parent helpers, compiled with rustc against the built `gev_ai` rlib. Observations cover GetConsoleWindow, console code pages, GetConsoleMode on std handles, CONIN$/CONOUT$ open, GetConsoleProcessList console sharing, std handle types, explicit pipe stdin EOF, stdout/stderr bulk completeness, and private-console control-event self-delivery. Console parent helper also supports interactive echo and Ctrl+C/Ctrl+Break waiting; GUI parent helper launches the console probe through the accepted restricted launcher (`Console::Parent` / `Console::Hidden`).
  - `ai/src/launch/windows/console_probe_tests.rs` (registered under `#[cfg(test)]` in `ai/src/launch/windows.rs`): H2a.1 matrix tests for console parent, GUI parent, candidate hidden and detached test-only reference; asserts complete bulk pipe output/EOF and private-console control events.
  - `ai/src/exec/windows/tests/console.rs` (registered in `ai/src/exec/windows/tests/mod.rs`): H2a.2 tests using exact transport-shaped specs for hidden-shell launches and existing executor timeout/cancellation for Git Bash and PowerShell 7.
  - `scripts/h2a-console-probe.py`: builds the fixtures into `target/h2a-probes/` and drives the manual/automated commands without desktop automation.
  - Detector check passed without allowlist changes because new launch sites are recognized test-only paths.
- How:
  - Probes use the accepted restricted launcher for Parent/Hidden (and a test-only `Command::creation_flags(DETACHED_PROCESS)` control only as the detached reference). The GUI parent fixture links and calls the accepted restricted launcher from a genuine GUI-subsystem process detached from any console.
  - Shell candidate-hidden checks reconstruct the exact apps/args/environment produced by `spec_from_prepared` and launch them through `gev_ai::launch` with `Console::Hidden`, explicit pipes, null stdin. Timeout and explicit cancellation use the accepted executor unchanged (`execute_prepared` with its private Job Object), not console control events.
  - Control-event self-delivery uses `SetConsoleCtrlHandler` + `GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0)` only in private/new/hidden consoles; shared parent-console signalling is intentionally skipped to avoid signalling the test/interactive console.

### Probe commands

```text
cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1 --nocapture
cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console -- --test-threads=1 --nocapture
cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests -- --test-threads=1
cargo check --manifest-path ai/Cargo.toml
cargo check --manifest-path cli/Cargo.toml
python3 scripts/check-windows-launchers.py
python3 scripts/h2a-console-probe.py build
```

### Native observation matrix (native Windows, MSYS2/Git Bash launch environment; OS build 10.0.26300)

| Parent / policy | GetConsoleWindow | CP in/out | GetConsoleMode on piped std handles | CONIN$ / CONOUT$ | Console process count | Explicit pipe stdio / EOF / markers | Control event |
|---|---|---|---|---|---|---|---|
| Console parent / Parent (observed via fixture) | none in this session (console APIs present; headless/ConPTY observation; manual visibility needed) | 65001 / 65001 | err:6 on stdin/stdout/stderr (pipes) | ok:ft=2 / ok:ft=2 | 9 (parent 8, shares parent console) | all type=3 pipes; stdin 0 bytes eof=yes; stdout+stderr markers complete | skipped-shared (shares console; avoid self-signal) |
| Console parent / Hidden (CREATE_NO_WINDOW candidate) | none | 65001 / 65001 | err:6 on piped std handles | ok:ft=2 / ok:ft=2 | 1 (private hidden console) | all type=3 pipes; stdin 0 bytes eof=yes; markers complete | generation ok -> ctrl_break delivered |
| GUI parent / Parent (no console in parent) | 0x... (nonzero; new console window) | 65001 / 65001 | err:6 on piped std handles | ok:ft=2 / ok:ft=2 | 1 (new console) | all type=3 pipes; stdin 0 bytes eof=yes; markers complete | generation ok -> ctrl_break delivered |
| GUI parent / Hidden (CREATE_NO_WINDOW candidate) | none | 65001 / 65001 | err:6 on piped std handles | ok:ft=2 / ok:ft=2 | 1 (private hidden console) | all type=3 pipes; stdin 0 bytes eof=yes; markers complete | generation ok -> ctrl_break delivered |
| Detached reference (test-only, DETACHED_PROCESS) | none | err:6 / err:6 | err:6 on all | err:6 / err:6 | err:6 (no console) | all type=3 pipes; stdin 0 bytes eof=yes; markers complete | handler ok, generation err:6, no event delivered |
| Hidden bulk pipe (64 KiB each stream through accepted launcher) | n/a | n/a | n/a | n/a | n/a | stdout 65536 marker bytes + report, stderr 65536 marker bytes + marker, complete and EOF; no deadlock | n/a |

Key finding: `CREATE_NO_WINDOW` preserves a real console object (code pages, CONIN$/CONOUT$, console control events) while suppressing the console window for both console and GUI parents; `DETACHED_PROCESS` removes the console entirely and breaks console APIs/control events. From a GUI parent, `Console::Parent` creates a new console window handle; `Console::Hidden` does not. Console-parent `GetConsoleWindow` was `none` in this non-interactive/pseudoconsole session even for Parent, confirming manual desktop observation is required for window visibility.

### Actual shell compatibility results (H2a2)

- Candidate hidden through accepted launcher + exact `spec_from_prepared` args/env (Git Bash verified native launcher; PowerShell 7 `pwsh.exe`):
  - Git Bash: exit `Some(7)`, stdout `"bash-out"`, stderr `"bash-err"` (separate capture, no mixing).
  - PowerShell 7: exit `Some(7)`, stdout `"pwsh-out"`, stderr `"pwsh-err"`.
- Existing accepted executor (creation flags unchanged; parent-console policy, private Job Object):
  - Git Bash timeout: `TimedOut` (~0.37s observed for 350ms timeout), cleanup `Complete`; explicit cancellation: `Cancelled` (~0.06s after marker observed), cleanup `Complete`.
  - PowerShell 7 timeout: `TimedOut` (~0.37s), cleanup `Complete`; explicit cancellation: `Cancelled` (~0.37s after marker observed), cleanup `Complete`.
- Distinction: console control-event delivery (`ctrl_break` self-delivery in a private/hidden console) is separate from executor cancellation. Executor timeout/cancellation comes from the accepted ExecControl flag and Job Object termination path; no console control event is generated or relied upon.

### H2a.3 Manual desktop verification procedure (owner; outstanding)

Run from the repository root in an interactive Windows desktop session. Build once:

```powershell
cd C:\Users\ncode\scripts\gev
python scripts\h2a-console-probe.py build
```

1. Console parent, ordinary Windows Console Host (force conhost):
   - `conhost.exe target\h2a-probes\probe_console.exe --observe --tag conhost-console-parent --control skip-shared`
   - Expected: structured `OBS` lines with console code pages (65001 expected), `open_conin=ok:ft=2`, `open_conout=ok:ft=2`; no unexpected extra window; record `get_console_window` and whether a window is visible.
   - Candidate hidden: `conhost.exe target\h2a-probes\probe_console.exe --spawn hidden --child target\h2a-probes\probe_console.exe --tag conhost-hidden --control self --sleep-ms 3000`
   - Expected: no extra visible window; child `get_console_window=none`, `console_process_count=1`, `control_event=ctrl_break`, pipes/EOF markers complete.
2. Console parent, Windows Terminal as default terminal (repeat step 1 in Windows Terminal with default terminal set to Windows Terminal; use same commands, tags `wt-console-parent` / `wt-hidden`).
   - Expected: no extra visible window beyond the existing terminal; record whether any window flashes/appears and `get_console_window`.
3. GUI parent (run from cmd/PowerShell; GUI parent has no console):
   - Parent policy (expected unwanted new console window):
     `python scripts\h2a-console-probe.py gui-parent parent --tag gui-parent -- --control self --sleep-ms 3000 --read-stdin`
   - Hidden candidate (expected no window):
     `python scripts\h2a-console-probe.py gui-parent hidden --tag gui-hidden -- --control self --sleep-ms 3000 --read-stdin`
   - Repeat each under ordinary Console Host and with Windows Terminal as default terminal; record whether a window appears and whether the report file (`target\h2a-probes\gui-parent.txt` or printed report) shows `get_console_window` none/nonzero, code pages, `open_conin/open_conout=ok:ft=2`, `console_process_count=1`, markers complete.
4. Interactive extension stdio (extension dispatch must stay `Console::Parent` + inherited stdio):
   - Console parent helper with inherited stdio: `python scripts\h2a-console-probe.py console-parent parent --tag ext-stdio -- --inherit-stdio --echo-child`
   - Type `hello` and press Enter. Expected: `STDIN_LINE=hello` on stdout and `STDERR_LINE=hello` on stderr; stdin/stdout/stderr remain usable in both console hosts.
   - Repeat under both Console Host and Windows Terminal.
5. Interactive Ctrl+C and Ctrl+Break:
   - Start `python scripts\h2a-console-probe.py wait-control --tag conhost-ctrl-c --wait-ms 60000`; when `PROBE_READY` appears press Ctrl+C. Expected: `control_event=ctrl_c`.
   - Start `python scripts\h2a-console-probe.py wait-control --tag conhost-ctrl-break --wait-ms 60000`; when ready press Ctrl+Break. Expected: `control_event=ctrl_break`.
   - Repeat both under Windows Terminal default terminal; record whether each key reaches the child and the observed event (or timeout/interception).
6. Record OS build, terminal host, default-terminal setting, parent kind (console/GUI), policy, `GetConsoleWindow` value, window appeared yes/no, stdio result, control event received.

Compact result template:

```text
OS/build:
Terminal host / default terminal:
Console parent:
  Parent: window_appeared=yes/no get_console_window=... code_pages=... conin/out=... control_event=...
  Hidden: window_appeared=yes/no get_console_window=... code_pages=... conin/out=... control_event=...
GUI parent:
  Parent: window_appeared=yes/no get_console_window=... code_pages=... conin/out=... control_event=...
  Hidden: window_appeared=yes/no get_console_window=... code_pages=... conin/out=... control_event=...
Interactive extension stdio (Parent): usable=yes/no stdout/stderr observed=...
Interactive Ctrl+C: received=yes/no event=...
Interactive Ctrl+Break: received=yes/no event=...
Notes/differences:
```

### H2a.4 Policy recommendation (conditional on manual observations)

- Windows shell executor (`ai/src/exec/windows/supervision.rs`): recommend adding ONLY `CREATE_NO_WINDOW` to the existing creation flags (alongside `CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`), leaving handle list, suspended creation, assignment/close/resume order and cancellation untouched. Evidence: hidden candidate preserves private console APIs/control events, closes the GUI-parent unwanted-window gap, and both Git Bash and PowerShell 7 execute/capture output/exit/timeout/cancel correctly with complete pipes. Conditional on owner's desktop visibility evidence and no unresolved terminal-host disagreement.
- rrg outline (`cli/src/document.rs`): set `Console::Hidden` for the Windows restricted launcher call. Keep null stdin, separate stdout/stderr `Pipe`s and `wait_with_output` concurrent draining; preserve existing captured stderr (no explicit stderr policy change required from observations). Evidence: hidden candidate from both parent kinds has private hidden console, complete/EOF pipes, separate stderr capture. No shell-specific difference for rrg; conditional only on same desktop visibility evidence.
- Interactive extension dispatch (`cli/src/extensions.rs`): keep `Console::Parent` (no change). Extension dispatch deliberately inherits stdio for interactive extensions; hidden would change console attachment/interactive behavior and is not supported by these probes. Manual interactive stdio and Ctrl+C/Break verification remains required.
- Parent/shell differences: no shell-specific functional difference was observed; the material difference is parent kind for `Console::Parent` (console parent inherits existing console; GUI parent allocates a new console window). `Hidden` is parent-independent for console API availability and avoids the new window in both. `CREATE_NO_WINDOW` still creates a private console object; use detached only if a future caller explicitly requires no console (not recommended for shell/rrg/extension paths).

### Verification

- `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1 --nocapture`: 25 passed, 0 failed (includes 3 new H2a1 tests + existing 22 launcher/native tests); observed matrix lines printed for console parent, GUI parent and detached/bulk.
- `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::console -- --test-threads=1 --nocapture`: 2 passed, 0 failed (hidden shell command/output/exit for Git Bash + PowerShell 7; executor timeout + explicit cancellation for both shells).
- `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests -- --test-threads=1`: 15 passed, 0 failed.
- `cargo check --manifest-path ai/Cargo.toml` and `cargo check --manifest-path cli/Cargo.toml`: passed (same two pre-existing unused-import warnings in `ai/src/exec/windows.rs`).
- `python3 scripts/check-windows-launchers.py`: passed, `reviewed=25 findings=48 path-test-only=23` categories include new test-only sites; no unreviewed launch site.
- `rustfmt --edition 2021 --check` on all new Rust files: clean; `python3 -m py_compile scripts/h2a-console-probe.py`: clean; `git diff --check`: clean.
- Script smoke: `python3 scripts/h2a-console-probe.py build`, `console-parent parent/hidden`, `gui-parent parent/hidden`, `wait-control --wait-ms 50`, `interactive-echo` exercised.

### Left over / missing evidence

- Manual desktop verification (H2a.3) is outstanding: visible-window appearance under ordinary Console Host vs Windows Terminal default terminal, GUI-parent parent/hidden visual observation, interactive extension stdio, and real interactive Ctrl+C/Ctrl+Break delivery. Headless automated success is not substituted for this visual/interactive evidence. H2 production flag changes remain conditional on it; stop at H2a awaiting review and owner evidence.
- Observed `GetConsoleWindow=none` for console-parent runs in this session even under Parent (console APIs present); cannot establish visible-window behavior from this environment alone.
- No production console flag changes, no H2b, no executor ownership/custody changes, no daemon/editor migration, no new dependencies, no full CI, no merge.
- Implementation/verification time: Started 2026-12-21T21:39+08:00; Completed 2026-12-21T21:47+08:00 (~8 minutes active excluding compilation and manual desktop verification).

## Owner desktop evidence (recorded 2026-12-21, interactive Windows desktop session)

Appended after H2a checkpoint by the H2b session; earlier record text unchanged.

- **GUI parent / Parent policy:** produced a visible terminal window for the child's lifetime. Console window handle, code pages 65001, `CONIN$`/`CONOUT$`, process count 1, Ctrl+Break delivery and exit 0 were observed.
- **GUI parent / Hidden policy:** produced no visible window. All other reported console observations remained identical.
- **Interactive extension stdio (Parent):** echo returned `STDIN_LINE` and `STDERR_LINE` for typed input. All three standard handles were character devices in the shared console.
- **Interactive Ctrl+C:** reached the child. The Python wrapper also received `KeyboardInterrupt`, consistent with shared-console delivery.
- **Physical Ctrl+Break:** unavailable because the keyboard has no Break key. Private-console self-delivery was verified separately (see H2a automated observation matrix).

### Residual verification limitations for H-E1

- Physical interactive Ctrl+Break delivery was not verified; the test keyboard has no Break key. This must not be claimed as verified.
- Separate ordinary conhost vs Windows Terminal terminal-host verification was not separately evidenced by the owner desktop session. This must not be claimed as verified without supporting evidence.
