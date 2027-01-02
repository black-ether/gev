Agent: Pi
Start time: 2026-12-25 13:50:34 +0800
End time: 2026-12-25 13:54:50 +0800

- Outcome: done — Groq response-only `channel` is excluded from assistant replay while other provider extras remain preserved; verified with unit/integration tests and a live two-request Groq SHELL loop.

## Requirements checklist

- [x] Fix Groq assistant replay rejection caused by response-only `channel`
- [x] Keep other provider-specific replay fields intact and scope the exclusion to the verified Groq endpoint
- [x] Verify with a real local Groq API call loop
- [x] Run affected tests and leave a task record

## What changed

- `ai/src/client/protocol.rs`: added `replay_excluded(cfg, field)` for `channel` on `api.groq.com`; `build_native_request_body` filters excluded fields from assistant replay extras after cloning `reasoning_replay.extras`. Response provenance and other extras (for example `provider_specific_fields`) remain intact, and non-Groq endpoints are unchanged.
- `ai/tests/ai_native_wire.rs`: extended the provider-fields fixture with a `channel` delta and asserted other endpoints preserve it; added `groq_replay_drops_response_only_channel_and_keeps_other_provider_fields` covering the Groq exclusion and a non-Groq preservation control.

## How

- Real replay evidence used the recorded Groq follow-up request with the stored `groq-main` credential through the local proxy (`127.0.0.1:17890`, matching reqwest system-proxy behavior):
  - exact recorded body → HTTP 400: `messages.2 ... property 'channel' is unsupported`
  - same body with only `channel` removed → HTTP 200 streaming response
  - same body with `channel` and `reasoning` removed → HTTP 200
- That pinned `channel` as the sole blocker and `reasoning` as accepted, so the fix removes `channel` only on replay for the Groq host, aligned with the Step 5 endpoint/model compatibility obligation rather than dropping unknown provider fields globally.

## Verification

- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire -- --quiet`: 21 passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell --test ai_session --test ai_client -- --quiet`: `se1_shell` 72, `ai_session` 11, `ai_client` 13 passed.
- `cargo test --manifest-path ai/Cargo.toml --lib -- --quiet`: 681 passed, 3 pre-existing `launch::windows::console_probe_tests` failed with OS error 206 (documented Windows environment limitation).
- Live Groq check after `cargo build --manifest-path cli/Cargo.toml`: `./target/debug/gev.exe -a --provider Groq "Use the shell tool to run 'python --version' and report the exact output."` completed with a committed SHELL batch and a follow-up answer; recorded session `20261225-055138-18f4697f45fadeb0` shows request 1 `finish_reason: tool_calls`, `native_result` succeeded, `native_batch` committed, request 2 HTTP 200 `finish_reason: stop`, `turn_end` `answered`; the replayed assistant message no longer contains `channel` and still carries `reasoning`.
- `git diff --check` passed.

## Left over

- OpenRouter `nvidia/nemotron-3-ultra-550b-a55b:free` remains an upstream Nvidia/provider 404 unrelated to native tool calling; owner will check it separately.
- Pre-existing untracked `docs/Pi-style context compaction and overflow recovery for Gev.md` was left untouched.
- Commit is local on `feat/agent-cli-usability`; no push performed.

## Original prompt


leave a task record at the end when you done
