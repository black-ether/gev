Agent: gev agent
Start time: 2027-01-02 22:12 +0800
End time: 2027-01-02 23:18 +0800

- Outcome: done — two profile settings (session active time, wall-clock timestamp), each with an enable switch and a positive round interval, drive a round-status snapshot sampled once per due round boundary from the existing ActiveClock and the host local clock. The same snapshot is injected as delimited harness metadata into that round's provider request, recorded as a `round_status` transcript event (and as a host transcript outcome), and displayed as a status line inside the existing `TURN n · ROUND n` header block. Cadence runs on a persisted session-wide round number, so it survives turns, interruptions and resumes; nothing accumulates in the model context. Branch `feat/session-timing-status`, committed and pushed, not merged.

## Requirements checklist

- [x] Two profile settings (session active time, wall-clock timestamp), each enabled/disabled with a positive round interval; registered in the profile configuration (`profile.rs` parse/render/edit/capture) and the profile page (`settings.rs` registry rows, defaults, template, state, set/reset)
- [x] Round status sampled once per due round boundary (interval 1 = every round); both due fields combined into one update; disabled settings produce no status
- [x] Active time uses the existing cumulative session active-time counter; timestamp uses the executing host local wall clock with its UTC offset
- [x] Session-wide round number (persisted) keeps cadence consistent across turns and resumes
- [x] One sample distributed to all consumers (model context, transcript, CLI display)
- [x] Injected into model context before the corresponding provider request, identified as harness metadata (not user input), replaced per round so obsolete snapshots never accumulate
- [x] Recorded in the session transcript (log event, kept historically; host transcript outcome)
- [x] Displayed in the CLI through the existing round-status presentation (the round header block), not a standalone block
- [x] TURN SUMMARY always shows cumulative session active time regardless of the round interval
- [x] Reuses ActiveClock and session lifecycle; no polling, background workers, extra counters, extra provider requests or model-generated timing
- [x] Backward compatible with existing profiles and persisted sessions (`serde(default)` on new state fields; both settings default off)
- [x] Verification: independent intervals, disabled settings, coinciding intervals, multiple turns, resume, timestamp formatting, three-consumer consistency

## What changed

- `ai/src/session/round_status.rs` (new): `RoundStatus` (round, optional `active_ms`, optional `timestamp`), `due(round, enabled, interval)`, `summary_line`, `harness_block`, `compact_duration`, `local_now`/`local_timestamp`/`format_local` (platform local time + UTC offset derived from the local/UTC readings, rounded to the minute), plus unit tests.
- `ai/src/session.rs`: `Outcome::RoundStatus(RoundStatus)`; `session_round` and `round_status` fields; `sample_round_status` (due check and one-shot sample for the round being built), `commit_round_status` (counts the round, logs the transcript event, queues the outcome), `build_round_outbound` (installs the sample for the build and commits it only when the projection succeeds, so a refused round consumes nothing and reports nothing); `turn_system` appends the harness block for the sampled round; the sample clears at turn end (`finish_turn`, `close_turn_cancelled`).
- `ai/src/session/native.rs`: the two follow-up dispatch sites (textual-tool nudge, batch follow-up) build through `build_round_outbound`; the length-rejection retry keeps the same round and snapshot.
- `ai/src/session/state.rs`: `PersistedState.session_rounds` (`serde(default)`), written from `session_round` and restored on resume.
- `ai/src/ailog.rs` + `ai/src/ailog/embedded.rs`: additive `round_status` transcript event (turn, round, active_ms, timestamp) on both storage paths.
- `ai/src/client/config.rs`, `ai/src/profile.rs`, `ai/src/settings.rs`: the four settings (`session_active_time`, `session_active_time_rounds`, `wall_clock_timestamp`, `wall_clock_timestamp_rounds`) with defaults off/1/off/1, positive-interval validation, render/capture/edit, registry rows (Display group), template, state, set/reset and resolution into `AiConfig`.
- `cli/src/embedded/live.rs`: `LiveRenderer` holds a pending snapshot and commits it in the round header block (`begin_round`, plus `flush_round_status` for a turn's already-open first round); `PlainDisplay` prints the same line; the local duration formatter now reuses gev-ai's `compact_duration`.
- `cli/src/profile_cmd.rs`: profile capture includes the four settings.
- `tui/src/app/ai_panel/conversation.rs`: `Outcome::RoundStatus` appends the status line to the editor transcript.
- Tests: `ai/tests/se1_shell_round_status.rs` (8), `ai/src/session/round_status.rs` unit tests (7), `ai/src/profile.rs` session-timing profile test, `cli/src/embedded/live.rs` live/plain display tests (2), `cli/tests/cli_ask.rs` end-to-end profile test; new `AiConfig`/`TurnSummary` fixture fields in `ai/tests`, `tui/src/app/tests.rs`.

## How

A round boundary is the existing dispatch preparation point: the outbound request is built in `send`, the textual-tool nudge or the native batch follow-up, and the sample is taken there (before the body is serialized) from the session-wide round counter + 1. `RoundStatus::due` decides each field independently (`enabled && round % interval == 0`), so intervals can differ, one field can be off and both can coincide into one update. Sampling reads the existing `ActiveClock` total (`Session::active_ms()`) and the host clock once; that one `RoundStatus` value is what `turn_system` renders as a `<gev_harness_status>` block, what the logger records as a `round_status` event, and what the host receives as an outcome.

Because the block is rebuilt from the current round's sample at every projection, and the sample is replaced or cleared at each boundary and at turn end, no obsolete timing instruction survives in the model context; the transcript event and host transcript keep every snapshot. The round counter is persisted, so a resumed session continues the same phase. `gev -c` (command generation) takes no status block, and with both settings off nothing is sampled, injected, recorded or displayed.

## Verification

- `cargo test --manifest-path ai/Cargo.toml`: whole suite passed — lib including the 7 new `session::round_status` tests and the new profile test, and every integration target including the new `se1_shell_round_status` (8 passed). Covers: disabled settings (no status, no injection), interval 1 on both fields coinciding into one update with matching display/injection/record values, independent intervals (active 2 / clock off), wall-clock-only interval 3 with only round 3 due, cadence across turns on the session round number, resume restoring the phase and the active total (due round on the restored count), and the `round_status` transcript event carrying the sampled values.
- `cargo test --manifest-path cli/Cargo.toml --bins`: 392 passed, 0 failed, 3 ignored (includes the settings registry coverage test, the cli profile-page/config tests and the 2 new live/plain round-status display tests). One flake seen in a parallel run (`tests::a8b_missing_credential_prompts_on_a_later_run`) passed when rerun alone and is unrelated to this change.
- `cargo test --manifest-path cli/Cargo.toml --tests`: all targets passed except the pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` failure (reproduced on the unmodified base commit in the previous task; a 10 s start-bound assertion on this machine). Includes the new end-to-end `round_status_profile_settings_display_inject_and_record_the_same_snapshot`, which runs `gev` under a profile enabling both settings and asserts the displayed `Active: … · <timestamp>` line, the harness block in the request body with the same values, and nothing at all when the settings are off.
- `cargo test --manifest-path tui/Cargo.toml`: no failures (editor arm compiles and the panel suite passes).
- `cargo check --manifest-path cli/Cargo.toml --all-targets` and `cargo check --manifest-path tui/Cargo.toml --all-targets`: clean.
- Not run: rrg tests (no dependency on the changed code), CI dispatch, and a live terminal smoke (the CLI presentation was verified through the renderer tests and the end-to-end stub run).

## Left over

- The TURN SUMMARY session-active-time segment stays always-on as built in the previous task (it satisfies "when active time is enabled, always display" without gating); do not read it as a setting-controlled display.
- A profile whose interval is set but whose enable switch is off reports nothing (by design), and the interval value is kept for when the switch is turned on.
- The timestamp is sampled from the OS local clock; on a platform without a civil-time API it falls back to UTC with a +00:00 offset.
- Editor display of the status line uses the existing transcript notice entry (no dedicated round-header rung in the editor panel).

## Original prompt
