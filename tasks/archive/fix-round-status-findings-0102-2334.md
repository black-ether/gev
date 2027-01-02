Agent: gev agent
Start time: 2027-01-02 23:34 +0800
End time: 2027-01-02 23:52 +0800

- Outcome: done — the three findings are fixed on `feat/session-timing-status`: the round-status snapshot is now committed after the turn is assigned (so the first turn's event carries `turn_id` 1, not 0), the native follow-up resolves the credential before the round boundary (a refused batch consumes no round, logs nothing and queues nothing) and the session-wide round counter is persisted durably at each increment, so an interruption before the idle save no longer replays rounds or due snapshots on resume. Committed and pushed on the branch, not merged.

## Requirements checklist

- [x] B1 turn attribution — sampled before the turn commit, now committed after `turn_seq`/log-turn assignment; test asserts the event carries the current turn on the first turn (and on the second)
- [x] B2 refused batch consumes a round — credential/key check moved ahead of the round build, matching `send` and the textual-tool nudge; test asserts no round consumed, no snapshot logged, no status queued
- [x] B3 interruption replay — counter persisted at increment time as a counter-only sidecar (no mid-send full save); test interrupts after a due round, resumes, and the cadence does not repeat
- [x] Only necessary tests (3 new, 1 assertion update); Windows suites run once; commit hash and test counts reported

## What changed

- `ai/src/session.rs`: `build_round_outbound` split into `build_round_outbound_deferred` (sample installed for the projection, returned) and the committing wrapper; `send` now samples before the build and calls `commit_round_status(round_sample)` after the turn is committed and its log turn opened; `commit_round_status` calls `persist_session_round` on every increment.
- `ai/src/session/native.rs`: the batch follow-up resolves the credential first and returns the refusal before `build_round_outbound`, matching the `send`/nudge order.
- `ai/src/session/state.rs`: `persist_session_round` (counter-only `round.json` sidecar via the existing atomic private write), `read_session_round`, and `resume` takes the higher of `state.json`'s `session_rounds` and the sidecar.
- Tests: `ai/tests/se1_shell_round_status.rs` — `round_status_events_carry_the_turn_they_belong_to`, `a_refused_follow_up_batch_consumes_no_round_and_reports_no_status` (one-read credential store double), `an_interrupted_session_does_not_replay_its_due_round_on_resume`; `cli/tests/cli_ask.rs` updated the session-directory entry count (4 -> 5) for the new sidecar.

## How

B1: the sample must exist before the outbound body is built (the harness block rides on the system layer), but the transcript event needs the turn it belongs to, so sampling and committing are now two steps: `send` keeps the sample from the deferred build and commits it right after `configured_turn`/`log_turn`, so the event lands after `turn_start` and carries the committed turn number. Native paths already run inside a committed turn and keep the one-step helper.

B2: the follow-up's key resolution was evaluated before the exchange commit but only matched after the round build; the refusal now returns immediately (`native_error`) before any round status is built, so no counter increment, transcript event or queued outcome happens for a refused batch.

B3: a full `save_state` mid-send would persist inconsistent mid-turn state, so the counter is written on its own as a small atomically-replaced sidecar whenever persistence is enabled; resume reads both and keeps the higher value. The full state keeps its own `session_rounds` field, so old sessions and states without a sidecar are unaffected.

## Verification

- `cargo test --manifest-path ai/Cargo.toml --test se1_shell_round_status` — 11 passed, 0 failed (8 existing + 3 new).
- `cargo test --manifest-path ai/Cargo.toml --lib` — passed (851 tests incl. `session::round_status` 9). One parallel-run flake (`session::b1_guard_tests::windows_session_recovers_dispatch_and_holds_until_settled`) passed when rerun alone.
- `cargo test --manifest-path cli/Cargo.toml --bins` — 392 passed, 0 failed, 3 ignored.
- `cargo test --manifest-path cli/Cargo.toml --tests` — all targets passed (cli_ask 57, cli_command 12, cli_delegate 26, cli_model 6, cli_pipes 70, cli_recovery 1, cli_setup 3, se3_embedded 102) except the pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` failure reproduced on the base commit earlier.
- `cargo test --manifest-path tui/Cargo.toml` — no failures.
- Not run: rrg tests (unaffected) and CI.

## Left over

- The `round.json` sidecar joins every recorded session directory, so the session directory now holds 5 entries instead of 4 (one cli assertion updated).
- The counter is persisted for every recorded session regardless of whether the timing settings are enabled; a session that never turns the settings on still writes the small sidecar per round.

## Original prompt
