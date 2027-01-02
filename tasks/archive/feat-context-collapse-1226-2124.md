Agent: Pi
Start time: 2026-12-26 21:24:02 +0800
End time: 2026-12-26 21:56:54 +0800

- Outcome: Implemented Part 2 context collapse. Closed file-backed segments now collapse oldest-first in the outbound projection under prompt-usage pressure, preserving user messages and first-segment tool results; file-less segments are skipped with a one-time warning; collapse outcomes/events and trim accounting are reported; length-rejection recovery collapses eligible segments, forces tool-output shortening, and retries once in the same segment round.

## Requirements checklist

- [x] Added `COLLAPSE_TRIGGER_PERCENT = 50` and `COLLAPSE_TARGET_PERCENT = 40` beside Part 1 cadence constants.
- [x] Proactive collapse evaluates only completed rounds' provider-reported prompt tokens against the declared window, engages at the next build, never estimates for the trigger, and stays inert with no window or no usage.
- [x] Collapse selects closed file-backed segments oldest-first until the anchor-ratio estimate reaches the target or nothing collapsible remains; monotonic, current segment untouched, canonical history untouched.
- [x] Collapsed ranges are replaced by a user-role index-entry message followed by pinned user messages and, for segment 1, pinned tool results in original order; metadata now retains history ranges and the index entry.
- [x] File-before-collapse skips file-less segments, warns once per segment naming its rounds and that it was kept in full because its file could not be written, and leaves overflow to the emergency ladder.
- [x] User messages and first-segment tool results are pinned across collapse, ladder stubbing, exchange dropping and forced recovery shortening; ladder exchange unit was inspected and changed so it cannot drop user messages.
- [x] Length rejection is classified case-insensitively from the seven specified phrases; every other error follows the unchanged ordinary error path with no retry.
- [x] Reactive recovery runs once per round, collapses all eligible closed segments, stubs unpinned historical tool results oldest-first, caps remaining unpinned results including the newest batch, bypasses the 8 MiB gate, preserves pins, and redispatches the same request without rerunning commands; failed attempt and retry count as one segment round; `context_recovery` event and notice recorded/emitted.
- [x] Recovery works without a declared window and on opening and follow-up dispatch in the shared Session layer; retry failure takes the ordinary error path and the session remains usable.
- [x] Per-segment `collapsed` recording event and `Outcome::Collapse`; CLI live gray and plain identical `collapsed rounds <a>–<b> · saved at <path>` line; editor ignores the outcome; turn summary trim accounting includes collapsed segment count and projected bytes with zero-suppressed segment wording.
- [x] Tests cover proactive collapse target/oldest-first, current segment/canonical history integrity, collapse pins and ladder pins, file-less skip/warning/overflow, monotonicity, accounting/events/display, no-window/no-usage, reactive recovery opening/follow-up/retry-fail/non-length/no-window, and single command execution.
- [x] Verified Windows-native only; named suites run once in the final pass; no WSL/Linux commands.
- [x] Flowork record archived; commit on feat/parallel-execution; not pushed.

## What changed

- `ai/src/session/segments.rs`: added collapse trigger/target constants, usage anchor, collapse planning helpers (`observe_usage`, `collapse_triggered`, `collapse_target_met`, collapsed/warned tracking, first-segment end), closed-segment history-range/index-entry metadata, length-rejection classifier, HTTP status parser, file-less warning text, and unit tests.
- `ai/src/session/native.rs`: rebuilt outbound projection with provenance pins; collapse projection replaces segment ranges with index entry + pinned items; proactive/forced collapse planning; pinned-aware trim ladder; forced recovery shortening; outbound collapse/warning reports; native unit tests for pins and exchange units.
- `ai/src/session.rs`: `Outcome::Collapse`, `TurnSummary.trim_segments`, collapse/warning reporting and `collapsed` events, projected request byte anchor recording, reactive recovery state, `context_recovery` event, retry dispatch that preserves the segment round, and pending projection outcomes.
- `ai/src/ailog.rs` and `ai/src/ailog/embedded/encode.rs`: `ToolConsumption` clone for retry relinking; schema keys for `removed_bytes`, `segments_collapsed`, `bytes_shortened`.
- `cli/src/embedded/live.rs`: shared collapse line rendered gray in live and identical in plain; trim summary includes nonzero collapsed-segment count; unit tests for collapse line and summary wording.
- `tui/src/app/ai_panel/conversation.rs`, `ai/tests/ai_session.rs`: ignore/name the new outcome.
- `ai/tests/context_segments.rs`: added proactive collapse, monotonicity, collapse pins, file-less skip/warning/overflow, opening/follow-up recovery, retry-failure, non-length, no-window, and no-usage tests.
- `ai/tests/se1_shell.rs`: updated context-bound fixtures to close segment 1 before exercising later-segment tool trimming; rewrote the exchange-drop test for pinned users and assistant-only units.

## How

- **Ladder exchange-unit finding.** Before Part 2, `complete_exchange_ranges` (inside `trim_to_fit`) scanned from history index 1 and produced oldest-first ranges of: `(User, Assistant without calls)`, `(User, Assistant-with-calls, ToolResults)` when not newest, `(User)` alone for trailing/unpaired cases, and standalone assistant messages. Dropping the oldest range therefore removed user messages. The unit is now only an unpinned assistant message without calls or an unpinned assistant-with-calls + ToolResults pair; user messages and pinned tool results are never part of a droppable range, and the parallel pin mask is drained with the messages. The stub step skips pinned tool results and the newest batch, and newest-batch shortening refuses/skips pinned results.
- **Trigger/estimate.** Every completed response updates `usage_anchor = (prompt_tokens, outbound body bytes)` when both are present. Proactive collapse triggers when `prompt_tokens*100 >= window*50`; each newly collapsed segment subtracts its serialized projected-byte delta from the anchor using the anchor's own token-per-byte ratio until `prompt_tokens * (anchor_bytes - removed) * 100 <= window * 40 * anchor_bytes`, or the closed list ends. Collapsed numbers only grow; reset clears them with the conversation.
- **Projection and pins.** `project_messages` iterates canonical history and closed ranges, replacing a collapsed file-backed range with the stored index entry plus original-order `User` messages and (only for segment 1) `ToolResults`, omitting everything else. A parallel pinned mask marks all user messages, all segment-1 tool results (until the first segment's history end), and the synthetic index message; collapse never touches canonical history.
- **File-less handling.** Closed segments store `file`, `index_entry: Option<String>`, and history range. A segment without a successful file write has no `index_entry`, is skipped by both proactive and forced collapse, and records a one-time warning outcome; warnings and collapses are committed only after a successful projection build.
- **Reactive recovery.** `AiEvent::Error` text is lowercased and matched against the seven required phrases. On a match, once per round (`round_recovery_attempted`), the key is re-resolved, `build_outbound` runs in Recovery mode (all eligible collapsed, file-less warned, forced shortening: stub all unpinned non-newest historical tool results oldest-first with `output removed`/saved path, then cap all remaining unpinned results >1024 bytes with `shortened_text`/`[output shortened]`, then normal gated trimming), a `context_recovery` event logs HTTP status/error/new collapses/trimmed bytes, the recovery notice is queued, and `dispatch_with(..., retry=true)` skips `begin_dispatch` so the failed attempt and retry share the tracker's in-flight round while getting a fresh request log ordinal. Opening recovery rebuilds from committed history (user already pushed); follow-up recovery reuses committed batch results and relinks recorded `ToolConsumption` indices from the rebuilt outbound. No execution path runs on retry.
- **Reporting/display.** `record_projection` logs one `collapsed` event per newly collapsed segment (`segment`, `first_round`, `last_round`, `path`, `removed_bytes`), emits `Outcome::Collapse`, emits file-less warning notices, and adds collapse counts/bytes to `trim_segments`/`trim_bytes` alongside ladder trims. The CLI renders `collapsed rounds a–b · saved at <path>` in gray live and identical plain; summary prints segments only when nonzero and preserves existing output wording.

## Verification

Windows native only; no WSL/Linux commands, builds, or tests were run. Scratch logs were removed after recording evidence. Release binary size baseline at `f97311c`: 10,903,040 bytes; final working-tree release build: 10,917,376 bytes (+14,336 bytes, +0.13%).

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 712 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 18 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 92 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_session`: exit 0; 11 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 216 passed, 0 failed, 3 ignored (pre-existing ignored tests).
- `cargo check --manifest-path tui/Cargo.toml --all-targets`: exit 0.
- `git diff --check`: exit 0.
- Not run: Linux/macOS builds/tests (standing Windows-only rule; reviewer verifies separately), other untouched CLI integration suites.

## Left over

- Profile/settings knobs for the collapse percentages and cadence remain Part 3; both percentages are constants in `ai/src/session/segments.rs`.
- Prior non-blocking observations L1/L2 remain unchanged.
- Not pushed (not requested).

## Original prompt


Context management Part 2 — collapse
Implement Part 2 of the context-management design in the gev repo (black-ether/gev), on branch feat/parallel-execution (baseline: Part 1 as accepted at d7545a1 plus the D-1 late-activation correction on top of it; the segment machinery is landed and accepted). This part makes closed segments collapsible in the outbound projection under context pressure, enforces the pins across every removal mechanism, reports collapses, and adds reactive recovery when a provider rejects a request as too long. Profile/settings knobs are Part 3 — the two percentages below are named constants for now, beside Part 1's cadence constants in ai/src/session/segments.rs.
Trigger and target (constants)
COLLAPSE_TRIGGER_PERCENT = 50, COLLAPSE_TARGET_PERCENT = 40, of the effective config's declared window (AiConfig.context_window).
After each completed round, the session compares that round's provider-reported prompt tokens with the window. When usage passes the trigger, collapse engages at the next request build (round boundary). With no declared window, or no reported usage, collapse never engages (the existing byte ladder remains the only guard). Never estimate tokens for the trigger.
When collapse engages, it collapses closed segments oldest-first until the estimated size lands at or below the target, or nothing collapsible remains. The estimate converts bytes at the session's own current ratio — the last reported prompt tokens over the projected byte size of the request that produced them — applied to each segment's projected byte size. The next round's reported usage corrects any miss; that is expected and needs no compensation logic.
Collapse is monotonic within a session: once collapsed, a segment stays collapsed. The collapsed set is re-evaluated at each request build from the latest reported usage, and only ever grows.
What collapse does to the projection
In build_outbound (after Part 1's checkpoint stripping, before the existing trimming):
A collapsed segment's history range is replaced by: one user-role message carrying the segment's index entry (the same text Part 1 renders as the segment file's header, path included), followed by the segment's pinned items in their original order (below). Everything else in the range is omitted from the projection. Canonical history is never modified.
The current, un-closed segment and any history after the last closed segment are never touched. Part 2 needs each closed segment's history index range; Part 1 retained round ranges and the boundary index — extend the retained metadata as needed.
File-before-collapse (standing ruling): a segment whose segment file was not successfully written (Part 1 marks it file-less) is never collapsed. When collapse engages and reaches such a segment, skip it, continue with newer segments, and warn the user once per such segment: a notice outcome naming the segment's rounds and that it was kept in full because its segment file could not be written. Overflow beyond that is the emergency ladder's job, as today.
Pins — binding on every removal mechanism
User messages are never stubbed, collapsed away, or dropped, in any segment, at any pressure.
The first segment's tool results are pinned the same way (the first segment itself may collapse, but its tool results stay inline alongside its user messages, after its index entry).
These pins also bind the existing trim ladder (trim_to_fit): its stub step must skip pinned tool results, and its exchange-dropping step must never remove a user message. First establish what the ladder's "complete exchange" unit actually is today; if dropping an exchange can remove a user message, adjust the unit so it cannot. State in the task record what the unit turned out to be and what you changed, if anything.
Reactive recovery — the provider rejects a request as too long
Today a provider error of any kind simply ends the turn (the session survives, but the same history is re-sent next ask and rejected again). Add recovery for length rejections specifically:
Detection. The session receives provider errors as HTTP {status}: {detail} strings (AiEvent::Error). Classify an error as a length rejection iff its text contains, case-insensitively, any of: context_length_exceeded, maximum context length, prompt is too long, too many tokens, input is too long, request too large, reduce the length of the messages. Every other error keeps today's behaviour exactly — no retry, turn ends.
Recovery, once per round, when a length rejection arrives, before the turn is finished:
Collapse every eligible closed segment (file-backed; pins bind; the current segment exempt) — not merely down to the proactive target.
Rebuild the projection, then shorten oversized tool output in it: stub unpinned tool results oldest-first (the ladder's stub form), then cap the largest remaining results — including the newest batch's — with the ladder's existing shortening mechanics. Pins are always exempt. This forced pass runs regardless of the 8 MiB gate; the ladder's normal gated behaviour for ordinary builds is unchanged.
Redispatch the same request once. No command is re-executed — the retry re-sends the turn's opening request or an already-committed batch exchange. Segment accounting treats the failed attempt and its retry as one round.
Outcome. Tell the user with a notice: the provider rejected the request as too long, gev compacted the history and retried. If the retry succeeds, the turn continues normally. If it fails with any error, the ordinary error path runs — notice, turn ends, session stays usable. Never more than one retry per round; never loop.
Record a context_recovery event (error status, segments collapsed, bytes shortened) when recording is on.
This works with no declared window (detection comes from the error, not the window) and on both dispatch shapes (opening request and follow-up), embedded and daemon alike (it lives in the shared session layer).
Reporting
A collapsed recording event per segment collapsed (segment number, round range, path, projected bytes removed), when recording is on.
A collapse outcome per segment collapsed, carrying its round range and file path. The CLI renders it as a committed gray line in the live renderer and the identical line in the plain display, mirroring Part 1's checkpoint line: collapsed rounds <a>–<b> · saved at <path>. The editor ignores the new outcome, as it does the checkpoint outcome.
Collapse accounting joins the turn statistics' existing trim accounting: segments collapsed during a turn and the projected bytes they removed are counted, so the turn summary's trim segment reflects collapses alongside ladder trims. Keep the summary's wording composition rules (segments print only when nonzero).
Tests (all must pass)
A scripted session (the stub-provider fixtures from Part 1) with a declared window, driven past the trigger: the projection collapses oldest-first and lands at or below the target estimate; the current segment is never collapsed; canonical history and the recording stay complete.
Pins: at collapse pressure and under forced ladder pressure (stub step and drop step both exercised), user messages and first-segment tool results survive verbatim; no user message is ever dropped by the ladder.
Required test (standing ruling): a segment whose file write failed is never collapsed — it remains in the projection in full, the warning notice is emitted once, and overflow in that state is handled by the emergency ladder.
Monotonicity: once collapsed, a segment stays collapsed across later rounds and turns.
Accounting and display: a collapse during a turn appears in the turn summary's trim segment, the collapsed event is recorded, and the CLI line renders in both display modes.
No-window and no-usage sessions behave exactly as today.
Reactive recovery, against a stub provider: (a) the opening request rejected with an OpenAI-shaped context_length_exceeded error, then accepted on retry — the turn completes, the retried body shows collapsed segments and shortened output with user messages intact, and no command ran twice; (b) the same recovery on a follow-up request after a committed batch, its commands not re-run; (c) the retry also rejected — the turn ends with the error notice and the session answers a subsequent ask; (d) a non-length error (401/429) triggers no recovery and no retry; (e) a no-window session recovers the same way.
Verification scope — read carefully
Run tests Windows-natively only, each named suite once (gev-ai lib and the integration suites you touch, the gev-cli binary tests). No WSL or Linux runs — Linux verification is done separately by the reviewer. If a test cannot run on Windows, report it as not run and move on; do not spend time on cross-platform investigation.
Close-out
Leave a Flowork task record for the run, including the ladder exchange-unit finding. Commit on feat/parallel-execution. Do not push.
