Agent: Pi
Start time: 2026-12-26 21:04:56 +0800
End time: 2026-12-26 21:10:46 +0800

- Outcome: Implemented D-1 late activation. Checkpointing now activates only when a completed round's provider prompt tokens first reach 7% of a declared window, at any round; the pre-activation fifth-round arm no longer fires, no-window sessions never checkpoint, and post-activation five-round cadence continues from the first closing round. Updated cadence/integration coverage and added light, no-window, late-crossing, and early-crossing tests.

## Requirements checklist

- [x] Removed pre-activation round-five arming; unactivated first segments never send the note
- [x] Activation occurs on the first completed-round prompt-usage crossing of 7% of declared `AiConfig.context_window` at any round; next request armed and its response closes first segment with re-ask/mechanical behavior unchanged
- [x] Post-activation cadence continues every 5 rounds from the first segment's closing round
- [x] No declared window produces no checkpoints ever; no round fallback
- [x] Light and no-window sessions driven 12 rounds emit no notes, checkpoint outcomes/events, or segment files; requests have no synthetic user messages
- [x] Late crossing at round 12 arms round 13, closes first segment 1–13, and closes next segment 5 rounds later (14–18)
- [x] Early crossing at round 2 activates and closes promptly (round 3)
- [x] Re-scripted two-boundary integration test with a declared window and round-4 usage crossing; armed-only note, stripping, file, and event assertions retained
- [x] Updated cadence tests without deleting extraction, slug, file, cancel-recovery, re-ask, or failed-dispatch coverage
- [x] Verified Windows-native only: gev-ai lib, context_segments, and affected se1 suites once each
- [x] Flowork record archived; commit on feat/parallel-execution; do not push (completed at close)

## What changed

- `ai/src/session/segments.rs`:
  - Added activated-state gating to the round cadence (`cadence_round_armed` requires `segments_closed > 0`), so round 5 (or any round) cannot arm an unactivated first segment.
  - Renamed `early_pending` to `activation_pending`, clarified module/constant docs, and kept the existing integer comparison `tokens * 100 >= window * 7` for first activation.
  - Rewrote cadence unit tests: added 12-round light and no-window tests and a late round-12 crossing test that checks rounds 1–13 and 14–18; updated early-trigger, re-ask, and failed-dispatch tests to activate through usage.
- `ai/tests/context_segments.rs`:
  - Added `reply_one_usage`, `note_count`, and no-activity assertion helper; set declared windows/usage crossings for existing boundary, recording-off, cancel-recovery, and write-failure tests.
  - Added integration tests for light usage (12 rounds), no-window high usage (12 rounds), late crossing at round 12 (closing rounds 1–13 and 14–18), and early crossing at round 2 (closing rounds 1–3).
- No production changes outside the segment tracker and its tests.

## How

- `cadence_round_armed` is the only round-based arm leg and returns false until at least one segment has closed. Activation still occurs in `on_response` only while `segments_closed == 0`, using the existing 7% integer comparison against `context_window`; setting `activation_pending` arms the next request and leaves re-ask/mechanical close and transactional cancel behavior unchanged.
- After the first segment closes, `segment_start_round` advances to `last_round + 1`, and the existing exact fifth-round-of-segment test arms the next boundary. With no declared window `activation_pending` never becomes true, so no arm or close can ever occur.
- Integration tests use the stub provider's usage chunks to control crossings precisely: round 4 for the existing boundary fixtures, round 12 for late activation, round 2 for early activation, and always-under-6% or no-window/high-usage fixtures for the no-checkpoint cases. No-activity tests inspect all outbound request message arrays plus logger events and the lazy segment directory.

## Verification

Windows native only; no WSL/Linux commands, builds, or tests were run. Scratch logs under `../scratch/gev/fix-segment-late-activation/` were removed after recording evidence.

- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 8 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 706 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 92 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- Not run: CLI binary/other suites (no production changes outside `ai/src/session/segments.rs`; CLI untouched), and Unix/macOS checks (standing Windows-only rule; reviewer verifies Linux separately).

## Left over

- Prior non-blocking observations L1 (commands index omits pre-start refused commands) and L2 (some logger-less tests can write real user session directories) remain unchanged.
- Linux verification remains for the reviewer.
- Not pushed (not requested).

## Original prompt



CM Part 1 correction — D-1 late activation
Apply this correction in the gev repo (black-ether/gev), on branch feat/parallel-execution (baseline d7545a1, Part 1 as accepted). Jojo amended the D-1 cadence ruling: checkpointing activates on usage, not rounds. Everything else in Part 1 (the note, the extraction contract, segment files, events, display) is unchanged.
The change
In the segment tracker (ai/src/session/segments.rs and its call sites):
Remove the round-based arming leg. The fifth-round-of-segment arm must no longer fire before checkpointing has activated. A session in its first segment, not yet activated, never sends the solicitation note — at round 5 or any other round.
Activation: when a completed round's provider-reported prompt tokens first reach 7% of the declared window (the existing integer comparison; the window is AiConfig.context_window), checkpointing activates: the next request is armed, and its response closes the first segment (with the usual re-ask-once, then mechanical close, unchanged). This evaluation applies at any point in the session — the crossing may happen at round 2 or round 30; the current code only evaluates it before the first close, which is the right state condition (not yet activated = no segment closed and no activation pending), but the round-based arm must not pre-empt it.
After activation, the existing cadence continues unchanged: a segment closes every 5 rounds from the first segment's closing round.
No declared window → no checkpoints, ever. With the round leg gone this falls out naturally (activation needs a window); keep it that way — do not substitute any round-based fallback.
A session that never crosses 7% produces no notes, no checkpoint outcomes, no segment files, and no recording events. Its outbound requests are byte-identical to pre-Part-1 behaviour.
Tests
Update the cadence tests that assert the old rule; do not delete coverage wholesale (the extraction, slug, file, and cancel-recovery tests are unaffected). Required coverage under the new rule:
A light session (window declared, reported usage always under 7%) driven 12+ rounds: no request carries the note, no checkpoint outcome or event, no segment file.
A no-window session driven 12+ rounds: the same.
A late crossing (usage first reaches 7% at, say, round 12): the next request is armed, its response closes the first segment covering rounds 1–13, and the following segment closes 5 rounds later.
An early crossing (round 2) still activates and closes promptly, as before.
The two-boundary integration test is re-scripted so its stub usage crosses 7% of a declared window at the intended point; its other assertions (armed-only notes, stripping, files, events) stand.
Verification scope — read carefully
Run tests Windows-natively only, each named suite once (gev-ai lib, context_segments, and any other suite the change touches). No WSL or Linux runs — Linux verification is done separately by the reviewer. If a test cannot run on Windows, report it as not run and move on.
Close-out
Leave a Flowork task record for the run. Commit on feat/parallel-execution. Do not push.
