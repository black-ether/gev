Agent: Pi
Start time: 2026-12-27 12:08:05 +0800
End time: 2026-12-27 12:17:06 +0800

- Outcome: Added `collapse_protect_recent_segments` (default 1) across the strict profile/config/policy/daemon/editor/show/capture/template path and restricted proactive collapse to closed segments older than the newest protected count. Reactive recovery still collapses every closed segment; protected fileless segments emit no warning until eligible and considered. Added the required scenario, validation, recovery, fileless, and round-trip tests and updated existing collapse fixtures without weakening assertions. Windows-native named suites passed once each; committed as its own commit and pushed.

## Requirements checklist

- [x] Add strict profile setting `collapse_protect_recent_segments` (non-negative integer, default 1; negative or non-integer fails profile load naming the field) on the same path as the other context-management settings: raw profile option, allowed keys, effective config, per-turn `SegmentPolicy`, daemon dispatch, editor profile carry, profile show/capture/template.
- [x] Change only the proactive-collapse branch of `build_outbound` to exclude the newest `collapse_protect_recent_segments` closed segments; a segment becomes eligible once that many newer segments have closed; no eligible segments means proactive collapse does nothing that round; target shortfall tolerated with no new error/notice.
- [x] Keep recovery branch, trigger, target, oldest-first/stop-at-target, file-before-collapse, pin mask, trim, ladder, and recording unchanged; recovery ignores protection and still collapses every closed segment; previously recovery-collapsed protected segments stay collapsed.
- [x] Skip protected segments before the fileless check so a fileless protected segment emits no warning while protected; its one-time warning fires when eligible and considered.
- [x] Update existing collapse fixtures that assumed newest closed segment collapses proactively, by adding a segment or explicitly setting `collapse_protect_recent_segments = 0` where that is the behaviour under test; never weaken assertions, note any test whose meaning changed.
- [x] Add all required tests: default 1 with target unmet (oldest collapses, newest full); default 1 with three segments and later eligibility; setting 0 collapses newest proactively; setting 2 exempts two newest and exactly-two does nothing; invalid negative/non-integer profile load; recovery ignores high protection; fileless protected no warning then warning once; profile show/capture/template and daemon dispatch resolution including omitted default 1.
- [x] Run Windows-native named suites once each: gev-ai lib, context_segments, ai_session, se1_shell, se1_embedded_log, ai_client, ai_native_wire, cli_pipes, cli bin, tui check; report not-run Linux/macOS.
- [x] Close out with Flowork task record, own commit on `feat/parallel-execution`, and push.

## What changed

- `ai/src/client/config.rs`: added `DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS` alias (1) and `AiConfig.collapse_protect_recent_segments`, initialized in `Default` and `config_for`.
- `ai/src/client/tests.rs`: asserted the default value is 1.
- `ai/src/session/segments.rs`: added `COLLAPSE_PROTECT_RECENT_SEGMENTS = 1`, `SegmentPolicy.collapse_protect_recent_segments`, and copied it from resolved config in `from_config`/default.
- `ai/src/session/native.rs`: in the proactive-collapse branch only, sliced closed segments to exclude the newest protected count before iteration, checking protection before the fileless warning check; recovery branch untouched.
- `ai/src/profile.rs`: added raw `Profile.collapse_protect_recent_segments`, expanded allowed keys and unknown-key text, strict non-negative integer parsing naming the field, resolution/override/editor carry in `apply_profile_limits`, render/capture/template support, `ProfileChanges` set/clear editing, and a validation/resolution/render/edit/template/default unit test.
- `cli/src/profile_cmd.rs`: added `collapse_protect_recent_segments` to `profile show`, both capture constructors, and a show/capture/effective-default/template round-trip test.
- `cli/src/daemon.rs`: added a daemon dispatch resolution test for omitted default 1, explicit 0 and 3, and invalid negative/non-integer rejection naming the field.
- `ai/tests/ai_client.rs`, `ai/tests/ai_native_wire.rs`, `tui/src/app/tests.rs`: added the new `AiConfig` field to explicit config literals.
- `ai/tests/context_segments.rs`: added the five required proactive-protection/fileless scenarios and updated existing collapse fixtures for the new default:
  - `proactive_collapse_lands_at_target_oldest_first_and_is_monotonic`, `fileless_segment_is_never_collapsed_and_warns_once_before_newer_collapses`, `first_segment_tool_results_stay_inline_when_first_segment_collapses`, `fileless_overflow_warning_falls_through_to_the_emergency_ladder`, `profile_settings_move_collapse_trigger_and_target_stop`, and `context_management_flip_on_off_on_preserves_state_and_resumes_collapse_and_checkpoints` explicitly set `collapse_protect_recent_segments = 0` because each pins a different behaviour requiring the newest (or only) closed segment to collapse proactively.
  - `reactive_recovery_on_opening_request_collapses_shortens_and_retries_once` sets `collapse_protect_recent_segments = 2` to assert recovery ignores protection at the closed-segment count.
  - No existing test's whole point was newest-segment proactive collapse at defaults; their original assertions are unchanged and their fixture meaning is preserved.

## How

- **Proactive projection.** `closed` is oldest-to-newest; `eligible_len = closed.len().saturating_sub(protect)` with `protect` saturated to `usize`; only `&closed[..eligible_len]` iterates. Already-collapsed segments are still skipped via the existing `collapsed` set, and the existing trigger/target/oldest-first/stop-at-target loop is otherwise unchanged. Protected segments are never reached by the iteration, so they cannot collapse or emit fileless warnings while protected. If `closed.len() <= protect`, the loop is empty and the round tolerates the unmet target with no notice.
- **Recovery and other paths.** The recovery branch still iterates all closed segments and ignores the new policy field; a recovery-collapsed segment remains in `collapsed`, so proactive collapse never resurrects detail and skips it as already collapsed. No changes to trigger, target, pins, trim, emergency ladder, or logging.
- **Settings.** `Profile` parsing requires a TOML integer and rejects negative or non-integer values with an error containing `collapse_protect_recent_segments`; omitted resolves to 1. The field follows `apply_profile_limits` (used by resolution, provider overrides, profile `apply_limits` editor carry), `ProfileChanges`, and profile render/capture/template. Daemon resolution reads it through `resolve_profile_config`.

## Verification

Windows native only; no WSL/Linux commands, builds or tests were run. Named suites were run once each with the default parallel harness. Focused pre-verification filters exercised the new/modified unit and integration tests before the final named-suite pass; they all passed.

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 732 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 57 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_session`: exit 0; 11 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 94 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_client`: exit 0; 13 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire`: exit 0; 21 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 54 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 224 passed, 0 failed, 3 ignored (pre-existing ignored).
- `cargo check --manifest-path tui/Cargo.toml --all-targets`: exit 0.
- `cargo check --manifest-path ai/Cargo.toml --all-targets` and `cargo check --manifest-path cli/Cargo.toml --all-targets`: exit 0 (pre-existing warnings only).
- `git diff --check`: exit 0; all edited files normalized to CRLF.
- Not run: Linux/macOS builds and tests (standing Windows-only rule; reviewer/Ether VM plus CI), and suites outside the named verification scope.

## Left over

- No known functional leftovers. The pre-existing untracked file `C：tempusage.txt` (not created or modified by this task) remains untouched. Changes are committed as their own commit on `feat/parallel-execution` and pushed as requested.

## Original prompt
