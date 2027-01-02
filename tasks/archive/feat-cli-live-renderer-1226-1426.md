Agent: Pi
Start time: 2026-12-26 14:26 +0800
End time: 2026-12-26 14:39 +0800

- Outcome: Built the v1 live stderr presentation for shell-aware embedded CLI asks (`gev -a` and profile shell asks), with a pure tested frame renderer and a thin TTY/VT/ticker/cursor writer; stdout remains answer-only and non-terminal stderr behaviour is unchanged.

## Requirements checklist

- [x] Add execution-started session outcome carrying execution id and display-safe command (base outcome absent locally).
- [x] Render bold per-round header, gray announce, animated thinking indicator, running/settled command lines, and gray per-round stats on stderr only when stderr is a TTY.
- [x] Enable Windows VT processing before ANSI and fall back to today's non-terminal behavior when unavailable.
- [x] Keep stdout answer-only and non-terminal stderr byte-for-byte unchanged; suppress only per-completion execution diagnostics while live.
- [x] Keep frame computation pure and unit-tested: started ticking line, parallel independent settlement out of order, measured duration, compact stats/bump/round1/no-usage.
- [x] Verify Windows natively once each: cli crate tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes; report counts and exit codes.
- [x] Commit on feat/parallel-execution, leave tree clean, push when finished.

## What changed

- `ai/src/session.rs`: added `Outcome::ExecutionStarted { execution_id, command }`; `start_execution` returns its `DispatchDescription` so the session can emit the display-safe command.
- `ai/src/session/native.rs`: emits `Outcome::ExecutionStarted` after a successful admission/start; refused slots still emit only their existing refusal outcome.
- `tui/src/app/ai_panel/conversation.rs`: editor ignores the new lifecycle outcome.
- `ai/tests/se1_shell.rs`: updated the exact outcome-order pin for logical rounds to allow the new started outcome after `AnswerCompleted`, and asserted its command.
- `cli/src/embedded/live.rs`: new pure `LiveRenderer`/`Frame` computation (header, announce, thinking dots, running/settled execution lines, stats formatting and bumps), its unit tests, and the thin terminal layer (`is_terminal`, Windows VT enable/restore, 100 ms ticker, cursor-up redraw, diagnostics note integration, finish/cleanup).
- `cli/src/embedded.rs`: starts live only for shell-aware embedded asks; routes announce through the live renderer; applies outcome batches and request-ordinal round changes alongside captured/diagnostics handling; passes live state to owner finish.
- `cli/src/embedded/diagnostics.rs`: exposes stderr duplication/start for the live writer; `shell_batch` suppresses per-completion execution diagnostics while live while keeping refusal/notice/disconnect diagnostics.
- `cli/src/embedded/finish.rs`: suppresses the terminal fallback completion diagnostic while live and finishes the live presentation before final recording/diagnostics shutdown.

## How

`LiveRenderer` is a pure state machine: apply outcomes/round transitions, then `frame(now)` derives committed and dynamic styled lines. The terminal wrapper serializes all live/diagnostic writes under one mutex, redraws only from the first dynamic row with cursor-up/clear-to-end, and ticks every 100 ms. Completion success is `exited` with exit code 0; settled durations come from `ExecResultSummary::duration_ms`, while running elapsed time comes from a local `Instant`. Round stats compare each direction with the previous round and omit round-one percentages and no-usage rounds. On Windows `SetConsoleMode` enables `ENABLE_VIRTUAL_TERMINAL_PROCESSING` on stderr; any check/VT failure returns `None` and leaves the existing non-terminal path byte-for-byte intact.

## Verification

Windows native only; no WSL/Linux test, build or verification was run. Each named suite was run once at the final revision after correcting task-owned failures:

- `cargo test --manifest-path cli/Cargo.toml --bin gev`: runner exit 0; 197 passed, 0 failed, 3 ignored. An earlier run failed one new live test assertion that incorrectly ignored ANSI colour between `|` and the percentage; the assertion was corrected and the suite rerun green.
- `cargo test --manifest-path ai/Cargo.toml --lib`: runner exit 0; 680 passed, 0 failed, 0 ignored (plus passing helper child invocations).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: runner exit 0; 84 passed, 0 failed, 0 ignored. An earlier run failed `logical_rounds_freeze_usage_and_transport_timing_before_redispatch` because it pinned `AnswerCompleted` as the batch's last outcome; updated for the new started outcome and rerun green.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: runner exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: runner exit 0; 53 passed, 0 failed, 0 ignored.

## Left over

- The stated base "execution-started outcome commit" was absent on local `feat/parallel-execution` (HEAD was `c404b20 Fix embedded ask recording resolution`). The missing outcome was implemented and committed as `9caf63d Add execution-started session outcome`, and the renderer commit sits on top of it.
- No interactive physical-TTY visual check was performed; the frame/state logic is covered by unit tests and the non-terminal byte behaviour by the existing suites. Linux verification remains separate.
- Push follows the closing commit.

## Original prompt


CLI live output renderer (v1) — implementation prompt for Pi
Base: the execution-started outcome commit on feat/parallel-execution

Follow Flowork

Build the live terminal presentation for embedded CLI asks in gev (gev -a and profile shell asks), rendering executions as they happen on stderr. Stdout stays answer-only, exactly as today. The presentation, per round of a turn:
A bold header line: TURN {t} · ROUND {n}. A one-shot ask is turn 1; the round increments per provider request within the turn.
The existing announce — provider and model name — at the start of the ask, rendered in the same gray as the rest of this presentation.
While awaiting the provider, an in-place animated thinking indicator: a word with cycling dots (the prototype cycles "thinking", "cooking", "let me cook"), replaced in place as the round progresses.
When an execution starts (the execution-started outcome), a line appears: $ {command} · {elapsed}s in gray, elapsed ticking in place roughly every 100 ms from a local clock. Executions in one batch each get their own line; the block of running lines is redrawn in place (cursor-up rewrite), and grows as further executions start.
When an execution completes, its line settles in place: green $ {command} ✓ or red $ {command} ✗, with the measured duration from the completion outcome (not the local clock). Settled lines stop moving; still-running lines keep ticking beneath them. Success is exit 0; signalled, timed-out, cancelled, spawn-failed and uncertain are ✗. Refused executions never started and keep their existing diagnostics line — no live line.
After each round, one gray stats line: [↓{prompt tokens}|{bump}%]·[↑{completion tokens}|{bump}%], token counts compact (17k, 6.2k). The bump is this round's count versus the previous round's, as a percentage change; round 1 shows the counts with no percentage. A percentage is yellow at 10% or above, green below. If the provider reported no usage for a round, print no stats line for that round. There is deliberately no context-window figure in this version.
V1 shows command lines and timers only — not live command output.
Machinery requirements:
Everything renders on stderr, and only when stderr is a terminal. When it is not, behaviour is byte-for-byte today's: the existing diagnostics lines, no escape codes, no animation. On Windows, enable virtual-terminal processing on the console before emitting ANSI; if that fails, fall back to the non-terminal behaviour.
While the live presentation is active it replaces the per-completion diagnostics lines for executions (no double-printing); refusal and notice diagnostics still print as today.
Build the frame computation as a pure function of renderer state (outcomes in, lines out) that is unit-testable without a terminal; the terminal writer (TTY check, VT enablement, tick timer, cursor movement) stays a thin layer over it. The renderer hooks into the embedded driver's existing outcome handling, alongside the captured/diagnostics application.
Tests: unit tests for the frame function — a started execution produces its ticking line; a parallel batch's lines flip independently as completions arrive out of order; the settled line carries the outcome's measured duration; stats-line formatting including compact tokens, the round-over-round bump, round 1 without a percentage, and a no-usage round printing nothing. The existing suites must stay green, including the non-terminal output behaviour they pin.

Commit on feat/parallel-execution on top of the execution-started commit; leave the tree clean; and push when finished.

Verification scope — firm rule, no exceptions. Run tests on Windows natively only. Do not run any test, build, or verification under WSL or any Linux environment — Linux verification is handled separately (Ether's VM and CI) and is not part of your work, however relevant it looks. Run only these, once each: the cli crate's tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes. Report per-suite counts with the runner's own exit codes. If a named test cannot run on Windows, or a failure looks Linux-specific, report it as not run and move on — do not switch environments to cover it.
