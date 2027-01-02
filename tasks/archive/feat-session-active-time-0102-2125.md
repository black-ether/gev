Agent: gev agent
Start time: 2027-01-02 21:20 +0800
End time: 2027-01-02 21:51 +0800

- Outcome: done — `gev-ai` now keeps one cumulative active-time counter per session (`ActiveClock`: one monotonic window opened at turn commit and closed by the existing turn-end paths, over a banked `Duration` that survives turns, interruptions and resumes), persisted as `active_ms` in `state.json` and surfaced in the CLI TURN SUMMARY header as a `session <n>` segment. Branch `feat/session-active-time` off `main` @ `eaff060`, committed and pushed; not merged.

## Requirements checklist

- [x] One cumulative active-time counter per session, monotonic clock
- [x] Active window covers provider request/thinking/response, tool execution and waiting, internal inter-round processing, context management and automatic retries
- [x] Excludes idle between turns, waiting for user input, paused/interrupted time, closed→resumed gap, detached scheduled jobs
- [x] Driven by existing session lifecycle events; no polling, no background workers, no separate thinking/tool counters
- [x] Parallel activity counted once (elapsed span, not the sum of activity durations)
- [x] Accumulated time preserved across turns, interruptions and session resumes
- [x] Persisted as accumulated duration, never as the monotonic reference
- [x] CLI summary surfaces the session active time

## What changed

- `ai/src/session.rs`: added the private `ActiveClock` (banked `Duration` +
  one optional `Instant` window) and the session's single `active` field.
  `Session::send` opens the window at turn commit (where the turn is
  committed work); `finish_turn` and `close_turn_cancelled` (the shared end
  path of answered/failed/cancelled/reset turns) close it. Public reads:
  `Session::active_time()` and `Session::active_ms()`. `TurnSummary` gained
  `session_active_ms` (`serde(default)`), filled by `completed_turn_summary`
  at the same moment the turn's own duration is computed.
- `ai/src/session/state.rs`: `PersistedState.active_ms` (`serde(default)`)
  written from `Session::active_ms()`; `Session::resume` restores it with
  `ActiveClock::restore`, leaving the resumed session idle.
- `cli/src/embedded/live.rs`: `compact_duration` (tenths under a minute, then
  `Nm Ns`, then `Nh Nm`) and a `session <active>` segment in the TURN SUMMARY
  header, omitted when no active-time figure exists.
- Tests: `ai/src/session/active_tests.rs` (clock unit tests),
  `ai/tests/se1_shell_active_time.rs` (turns, parallel batch, cancellation,
  persistence and resume), updated `TurnSummary` fixtures and assertions in
  `ai/src/session/state.rs` and `cli/src/embedded/live.rs`.

## How

One counter per `Session`, measured as elapsed active windows on the
monotonic clock rather than as a sum of activity durations. The window is
opened and closed only by the existing session lifecycle events: turn commit
in `send`, and the two turn-end paths already used for the turn summary and
logging (`finish_turn`, `close_turn_cancelled`). Because one window spans the
whole turn, provider thinking, tool execution and waiting, inter-round
processing, context management and automatic retries are inside it by
construction, and parallel executions cannot be counted twice. Nothing runs
in a thread, no polling was added, and no per-activity counter exists.

Exclusions follow the same boundaries: a closed window grows nothing, so idle
time between turns, waiting for user input and interrupted (cancelled) turns
add no time; a resumed session starts from the restored duration only, so the
closed-to-resumed gap is not counted; a detached scheduled job runs in its
own session, so its lifetime is outside this counter.

The monotonic reference (`Instant`) never leaves the process: only the
accumulated duration in milliseconds is persisted in `state.json`
(`active_ms`) and in `last_turn_summary.session_active_ms`. Both fields carry
`serde(default)`, so state written before this change still loads.

## Verification

- `cargo test --manifest-path ai/Cargo.toml`: all targets passed (lib 841,
  including 4 new `session::active_tests`; the new
  `se1_shell_active_time` binary 4 passed; every other ai target ok).
- `cargo test --manifest-path cli/Cargo.toml --bins`: 390 passed, 0 failed,
  3 ignored (includes the updated TURN SUMMARY pins and the new
  `compact_duration` test).
- `cargo test --manifest-path cli/Cargo.toml --tests`: all test binaries ok
  except the pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler`
  failure (100 passed, 1 failed). Reproduced on the unmodified base commit
  with this work stashed — it asserts a 10 s start bound and fails on this
  machine either way; unrelated to this change.
- `cargo check --manifest-path tui/Cargo.toml --all-targets`: ok (the editor
  links gev-ai and needed no change).
- Not run: the rrg crate tests (no dependency on the changed code) and CI
  (no workflow dispatch requested).

## Left over

- `gev session list` and the `gev session resume` header do not print the
  active time; only the TURN SUMMARY does. The resume header still shows
  rounds and turns.
- The `--quiet` one-line receipt still reports only the turn duration.
- The owner's prompt mentions "1. Active time" as the first improvement;
  only that item was supplied, so no second item was implemented.

## Original prompt
