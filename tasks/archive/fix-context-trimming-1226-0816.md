Agent: Pi
Start time: 2026-12-26 08:16:38 +0800
End time: 2026-12-26 08:34:41 +0800

- Outcome: Replaced the context-limit replay block with outbound trimming on every send and after every drained native batch; refuse only irreducible requests without blocking later sends.

## Requirements checklist

- [x] Replace replay block with trimming of requests over 8 MiB.
- [x] Replace oldest tool results with 'output removed', pointing to saved file if it exists.
- [x] If still too big, drop oldest complete exchanges.
- [x] If newest batch alone too big, shorten its results while keeping one result per call.
- [x] Tell the user what was trimmed and keep session log intact.
- [x] Apply on every send, not just after a batch.
- [x] If still cannot fit, refuse that request without blocking later ones.
- [x] Replace the test that expects reset block.

## What changed

- `ai/src/session/native.rs`: added bounded outbound trimming for requests over 8 MiB, with `TrimSummary` notices, saved-artifact path retention on removed tool results, oldest complete-exchange dropping, newest-batch result shortening with one result per call, and outbound message index mapping for `ToolConsumption`.
- `ai/src/session/native.rs`: `commit_native_batch()` now commits the complete assistant/result exchange to canonical history before building the follow-up; a context-limit failure no longer sets `replay_blocked` or drops the exchange.
- `ai/src/session.rs`: send-time projection trims on every send, queues the trimming notice for the user, and preserves history/logs; no context-limit replay block.
- `ai/tests/se1_shell.rs`: replaced the reset-block test with four tests covering newest-batch shortening, old tool-result replacement with a saved file path, oldest-exchange dropping on send, and refusal without blocking later sends.

## How

- Built the request from a cloned outbound projection so canonical `Session.history()` and existing research-log records stay untouched.
- Trim escalation: replace oldest non-newest tool results with `output removed` (plus `saved file: <path>` when the artifact exists), then drop oldest complete exchanges, then binary-search a byte cap that shortens newest-batch results while keeping every call's result entry.
- Compute `ToolConsumption.message_index` from the actual trimmed wire projection, and emit a user-facing `Outcome::Notice`/pending notice describing what was trimmed.
- If the minimum projection still exceeds 8 MiB, return `Refusal::ContextTooLarge` without setting `replay_blocked` or mutating history.

## Verification

- Baseline: `cargo test --manifest-path ai/Cargo.toml --test se1_shell native_hard_context_bound_refuses_and_blocks_replay_after_drained_batch -- --exact` passed before changes (1 passed), pinning the old reset-block behavior.
- `cargo check --manifest-path ai/Cargo.toml --tests` passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell native_context_bound -- --nocapture` — 4 passed, 0 failed.
- `cargo test --manifest-path ai/Cargo.toml --no-fail-fast` — all gev-ai unit and integration targets passed (678 lib tests; all integration suites incl. 67 se1_shell tests).
- `cargo check --manifest-path cli/Cargo.toml --tests` passed.
- `cargo check --manifest-path tui/Cargo.toml --tests` passed.
- `git diff --check` passed.
- CI: pushed `feat/gev-reshape` and dispatched full `scope=full` run [51871585207](https://github.com/black-ether/gev/actions/runs/51871585207) at `7c036a8a66f7cc5abd379ace10b49cdda4a2f9be` — queued at submission, not polled; outcome unverified.

## Left over

N/A

## Original prompt
Follow Flowork
Replace the replay block with trimming. When a request would exceed 8 MiB:

Replace the oldest tool results with 'output removed', pointing to the saved file if it exists.
If still too big, drop the oldest complete exchanges.
If the newest batch alone is too big, shorten its results, keeping one result for every call.

Tell the user what was trimmed and keep the session log intact. Apply this to every send, not just after a batch. If it still can't fit, refuse that request without blocking later ones. Replace the test that expects the reset block.