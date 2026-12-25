# refactor — remove NEED and dedicated machinery (NT1 Step 2)

## Report

- Outcome: **done — independently accepted by Ether at `69af82e`**.

Implemented NT1 Step 2 on `feat/agent-cli-usability`.

### What changed

- **gev-ai**: removed the `retrieval` module, NEED parser/types/response classification, fetch rounds and fetch outcomes, NEED dispositions, `HostDocument`/`Fetched`, NEED capability state/freshness/settings, and NEED prompt syntax/fetch promises. Plain NEED-shaped replies are now ordinary final answer text under every context policy. `Capabilities` is `{ shell: bool }` (default disabled). New profile renders/captures/templates omit `need`; editing a legacy profile retires `need` on write while preserving unrelated fields/comments. The retired key still accepts only booleans and is ignored; other unknown capability keys still reject.
- **Logging**: live `capabilities.need`, `max_fetch_rounds`, response `need` fields, retrieval events and live NEED increments are gone. Historical aggregate fields (`need_rounds`, `fetched_lines`, `fetched_bytes`, session `need_rounds`) remain serialized at zero so legacy log shapes remain readable; old logs themselves are untouched. JSON payload scrubbing remains.
- **CLI and daemon**: removed NEED host adapters and document `sections` IPC field; daemon protocol bumped **8 -> 9** and `Document` is strict `{ lines }`. Initial file/stdin context, snapshots, outline metadata, context-policy assembly, `gev -c`, daemon sessions and document-free Q&A remain. Shell freshness/display/help messages are shell-only; profile writes retire `need`.
- **Editor**: removed NEED exports/adapters, fetch outcome handling, `SettingId::Need`, `/settings/ai/need`, settings handlers and freshness NEED state; SHELL freshness and existing context/proposal flows remain.
- **Textual SHELL**: preserved arbitration, launch/execution/custody/cancellation, limits, must-answer feedback path and recording. The must-answer wording now names the SHELL limit instead of stale fetches.
- **Docs**: updated active README, MAP, ENGINEERING, TECHNICAL and `docs/tui/AI.md` to describe the retired NEED protocol, remaining context assembly and historical log fields. Historical `docs/archive/` and plan records were left as history.

### Removal boundaries and remaining NEED references

- No active NEED parser, dispatch loop, fetch capability, `HostDocument` implementation, `retrieval` module or live NEED log field remains.
- Remaining production references are deliberate:
  - Retired `need` profile-key validation/read/retirement in `ai/src/profile.rs` and CLI profile writes.
  - Historical zero-valued aggregate logging fields in `ai/src/ailog.rs` and `ai/src/ailog/embedded/state.rs`.
  - Source comments/tests documenting the retired boundary and asserting inert NEED-shaped text.
- Remaining test references are negative/regression checks: retired-key load and omission across embedded/daemon/retained sessions and profiles; inert NEED-shaped replies in ai/CLI/TUI/SHELL paths; absence of `/settings/ai/need`, live capability/response fields and retrieval events; stale `sections` IPC field rejection. No compatibility parser or active feature state was retained.
- No other repository was modified; native SHELL integration and overflow storage were not implemented.

### Verification

- `cargo test --manifest-path ai/Cargo.toml --lib`: 677 passed; 3 pre-existing Windows console-probe failures (`launch::windows::console_probe_tests`, OS error 206 filename/extension too long); the updated embedded verification expectation was fixed and rerun passing.
- `cargo test --manifest-path ai/Cargo.toml --test ai_stored --test ai_session --test se1_shell`: `ai_stored` 3 passed; `ai_session` 11 passed; `se1_shell` 53 passed. Earlier full ai integration sweep passed the other targets (including `ai_client`, `ai_host_proof`, `ai_real_provider`, `se3_a_admission`, Windows transport/custody).
- `cargo test --manifest-path cli/Cargo.toml --all-targets --no-fail-fast`: binary unit 196 passed (3 ignored); `cli_ask` 25, `cli_command` 11, `cli_delegate` 26, `cli_model` 4, `cli_pipes` 49, `cli_recovery` 1, `cli_setup` 3 passed; `se3_embedded` 23 passed with only `interrupt_guard_restores_the_previous_handler` timing out in this non-interactive Windows console environment (test and interrupt code are unchanged).
- `cargo test --manifest-path tui/Cargo.toml --lib`: 707 passed; `commands::` 50 passed after cleanup; `cargo check --manifest-path tui/Cargo.toml --all-targets` clean.
- `git diff --check` clean.


- Agent: Pi
- Started: 2026-12-25 02:03:44 +0800 (UTC+08:00)
- Completed: 2026-12-25 02:31:37 +0800 (UTC+08:00)
- Baseline: `cbf5977` on `feat/agent-cli-usability`
- Acceptance: NT1 Step 2 independently accepted by Ether at `69af82e` (closed 2026-12-25 09:46 +0800)

## Original prompt

Proceed with NT1 Step 2 under Flowork, following the revised implementation plan.

Remove NEED and its dedicated machinery across gev-ai, CLI, editor and daemon.

- Remove NEED invocation parsing, dispatch, capability state, settings, prompt instructions and dedicated host adapters.
- Remove NEED-only IPC fields and bump the protocol version if required.
- Preserve initial document context, snapshots, outlines, file/stdin input and editor functionality.
- Preserve historical recording compatibility and retired profile-key handling.
- Leave textual SHELL fully functional, including its existing limits and feedback paths.
- Remove dead code and obsolete NEED-specific tests rather than maintaining compatibility machinery for a retired feature.

Do not modify other repositories, integrate native SHELL or implement overflow storage.

Run affected local tests, document the removal boundaries and any remaining NEED references with justification, then commit and push for independent evaluation.

## Requirements checklist

- [x] Remove NEED parsing, dispatch, dispositions, fetch outcomes, live NEED recording and fetch promises from prompts.
- [x] Remove `Capabilities.need` active profile serialization, freshness, CLI/editor controls and display.
- [x] Accept retired `need` key on profile read without live state or write-back; preserve validation for other unknown keys.
- [x] Remove `HostDocument`, `fetch`, `Fetched` and NEED-only host adapters/IPC fields; keep shared document payloads, snapshots, outlines, context policy, editor target/selection/proposals, document-free Q&A.
- [x] Preserve legacy log readability and historical `need`/`retrieval` data; remove live NEED output.
- [x] Keep textual SHELL, execution/custody, cancellation and recording behavior unchanged until Step 3.
- [x] Bump IPC protocol version if serialized contract changes.
- [x] Remove dead code and obsolete NEED-specific tests; document remaining references with justification.
- [x] Run affected local tests, commit and push.
