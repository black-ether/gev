Agent: Pi
Start time: 2027-01-02 10:08:20 +0800
End time: 2027-01-02 10:15:00 +0800

- Outcome: Fixed the trim alias evaluation bugs. Note aliases are now `trim_1`, `trim_2`, ... and skip any candidate already used as a real call ID in the session or pending batch. Resolution no longer rebinds summaries that name a known non-pending alias or real ID onto the sole pending result; inference still covers only missing/unrecognized IDs when exactly one result is pending. Empty and `...` placeholder summaries are rejected without saving or replacing output. Implementation commit `8c576f5`; all required Windows-native suites pass.

## Requirements checklist

- [x] Fix B1 alias collision: use `trim_1`, `trim_2`, ... aliases and skip aliases already used as real IDs in the batch/session.
- [x] Fix B2 wrong inference: never apply a summary naming a known result to a different one; infer only when the ID is missing or unrecognized AND exactly one result is pending.
- [x] Reject `...` placeholder and empty summaries, leaving full output in place.
- [x] Add only necessary tests: sequential-ID B1 scenario, B2 known-not-pending, placeholder/empty rejection.
- [x] Run Windows-native named suites once covering every touched test target.
- [x] Close task record, commit changes, push when requested, and report commits, files, and test counts.

## What changed

- `ai/src/session/tool_trims.rs`: added an `alias` field to `NotedResult`; assigned positional `trim_1`, `trim_2`, ... aliases while skipping aliases reserved by real call IDs via `assign_aliases`; solicitation notes and dispatch alias maps now use the assigned alias; `parse_response` rejects summaries that are empty or exactly `...`.
- `ai/src/session/native.rs`: added `known_call_ids` covering history assistant calls, history tool results, and the pending batch; `trim_candidates` uses that set when assigning note aliases.
- `ai/src/session.rs`: resolution now treats aliases for non-pending results and known non-pending real IDs as non-inferable; only missing or unrecognized call IDs can be inferred onto the sole pending result. Added a resolver unit test for both known-alias and known-real-ID non-pending cases.
- `ai/src/session/state.rs`: updated the resume projection assertions to `trim_1`.
- `ai/tests/context_segments/support.rs`: note helper now renders `trim_N` aliases.
- `ai/tests/context_segments/tool_result_trim.rs`: updated existing alias replies to `trim_1`/`trim_2`; added sequential-ID B1 regression and placeholder/empty rejection tests.

## How

- Alias assignment happens once per projection after collecting noted results, using the full known-ID set from the session history plus any pending batch. Candidates increment monotonically and skip any candidate already present as a real call ID, so the note template and `Outbound.trim_aliases` always agree.
- Block resolution checks exact pending IDs first, then alias mappings whose target is pending. A block naming a known alias whose target is not pending, or a known real ID that is not pending, is left as prose and never inferred. Inference stays limited to blocks with a missing or unrecognized call ID when exactly one result is pending.
- Summary validity now rejects both empty text and the unchanged `...` placeholder during parsing, so the resolver declines the call without saving or replacing output.

Baseline reproduction before the fix:

- Sequential-ID B1 test failed with 0 trim outcomes instead of 2.
- Known-non-pending alias/id test failed by producing `ToolResultTrim` with `summary: "Wrong summary."` on `call_real`.
- Placeholder test failed by producing `ToolResultTrim` with `summary: "..."` on `call_ph`.

## Verification

Windows native only; default parallel harness; no Linux/macOS builds or tests were run. Every touched target covered.

- `cargo test --manifest-path ai/Cargo.toml --no-run`: exit 0; all ai test targets compile.
- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 817 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 63 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_session`: exit 0; 12 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire`: exit 0; 26 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell_context_bound`: exit 0; 6 passed, 0 failed, 0 ignored.
- `git diff --check`: exit 0; edited files normalized to CRLF.
- Not run: Linux/macOS verification; CLI/TUI suites (no public API or host-visible change).

## Left over

- None. Working tree was clean before this task; no pre-existing uncommitted changes remain.

## Original prompt


Follow Flowork. Branch feat/edit-native-cli at 05fbc5f. Fix trim alias bugs from evaluation NOT-YET.

B1 alias collision: aliases call_1.. collide sequential real IDs. Pending [call_2, call_3] templates call_1/call_2, exact-ID-first resolution misbinds, both summaries declined silently. Fix: alias prefix trim_1, trim_2... and skip any alias already used as a real ID in the batch/session.

B2 wrong inference: known alias naming a non-presented result gets inferred onto sole presented result, wrong summary replaces it. Fix: never apply summary naming a known result to a different one. Guess only when ID missing or unrecognized AND exactly one result pending.

Also: summary of "..." (unchanged template placeholder) or empty summary must be rejected, full output stays. Add test if missing.

Tests: only necessary — B1 sequential-ID scenario, B2 known-not-pending, placeholder/empty rejection. Windows-native named suites once, cover every test target touched.

Report commits, files, test counts. push when done.
