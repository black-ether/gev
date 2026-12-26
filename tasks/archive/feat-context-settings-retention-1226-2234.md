Agent: Pi
Start time: 2026-12-26 22:34:39 +0800
End time: 2026-12-26 22:50:47 +0800

- Outcome: Implemented Context Management Part 3. The four context-management thresholds/cadence settings are strict profile options resolved into the effective config and read by the session tracker per turn; `ai.toml` now strictly parses `segment_retention` (`keep`, `days:N`, `with-session`) with a shared setup-time sweep, post-session cleanup, live-session exemption and log preservation; defaults preserve Parts 1–2 behavior.

## Requirements checklist

- [x] Added the four raw profile options and strict allowed-key list entries following the `max_parallel_shell_calls` path.
- [x] Validated percentages in `1..=99`, interval as a positive integer, and effective `collapse_target_percent < collapse_trigger_percent` with errors naming the fields.
- [x] Resolved all four settings into `AiConfig` and through default/named profile resolution and daemon dispatch; the turn's config governs the session tracker even after a mid-session config/profile change.
- [x] Replaced Part 1/2 constant reads in segment behavior with resolved config values; constants remain only as default definitions; existing suites pass with defaults.
- [x] Added strict `ai.toml` `segment_retention` parsing beside `log_dir`: `keep` default, `days:N` positive integer, `with-session`; unknown values fail naming `segment_retention`.
- [x] Implemented the shared session-setup `days:N` sweep by session-directory last-modified time, deleting only segment files, exempting the process's own live sessions, and running no sweep under `keep`.
- [x] Implemented `with-session` cleanup after the session ends via `Session` drop, never while live.
- [x] Added tests proving each profile knob changes behavior, mid-session switch behavior, defaults, validation, and every retention mode (old/recent/live/logs preserved, with-session, keep).
- [x] Verified Windows-natively only in the named suites; no WSL/Linux commands.
- [x] Archived the Flowork record, committed on `feat/parallel-execution`, and pushed.

## What changed

- `ai/src/client/config.rs`: added default constants aliasing the Part 1/2 defaults, `SegmentRetention` with strict parser, `checkpoint_activation_percent`, `checkpoint_interval_rounds`, `collapse_trigger_percent`, `collapse_target_percent`, `segment_retention` and `log_dir` on `AiConfig`, strict `AiFile` parsing and `AiProviders` resolution/merge propagation, and `AI_TEMPLATE` retention comment.
- `ai/src/profile.rs`: added the four `Profile` fields, allowed keys and validation/cross-check, rendering/template/capture support, `ProfileChanges` scalar edits, profile resolution defaults/overrides, and unit tests for defaults, ranges, cross-check, render, edit and resolution.
- `ai/src/session/segments.rs`: added `SegmentPolicy` resolved from `AiConfig`, policy-aware cadence/activation/collapse logic (with Part 1/2 constants only in `SegmentPolicy::default()`), live-session registry, `sessions_root_for_log_dir`, segment-file-only removal, injected-clock sweep helper, shared `setup_segment_retention`, and retention updates.
- `ai/src/session.rs`: retained global retention/log-dir in the session, applied shared retention setup in `set_config`, set tracker policy from the turn/config at dispatch and response, and removed segment files on drop for `with-session`.
- `ai/src/session/native.rs`: set the tracker policy from the config at outbound projection and native response handling.
- `cli/src/daemon.rs`: added startup sweep from `ai.toml` before daemon serving so the daemon route inherits the sweep even before its first request.
- `cli/src/profile_cmd.rs`: showed the four settings in `profile show` and captured them explicitly in profile captures.
- `tui/src/app/ai_panel.rs`, `tui/src/app/ai_panel/config.rs`, `tui/src/app/ai_panel/selectors.rs`: carried `segment_retention` and `log_dir` into editor configs so editor sessions inherit retention and sweeps.
- `ai/tests/context_segments.rs`, `ai/src/client/tests.rs`, `ai/src/profile.rs`, `ai/tests/ai_client.rs`, `ai/tests/ai_native_wire.rs`, `tui/src/app/tests.rs`: added knob, validation, retention and mid-session-switch tests; adapted explicit `AiConfig` literals to the new fields.

## How

- **Profile settings path.** `Profile` raw options are `Option<u64>` parsed by `percent_field` (`as_integer` and `1..=99`) and `positive_rounds` (`as_integer` and `> 0`); effective target/trigger defaults are cross-checked during `parse_profile`, so invalid partial overrides (for example trigger 30 with default target 40) fail naming both fields. `render_fields`/`render_capture`/`profile_template` and span `edit_profile_text` cover all four. `apply_profile_limits` resolves omitted values to `DEFAULT_*` constants; `resolve_profile_config` and `apply_profile_overrides` also carry the global retention/log_dir from the merged provider set. Daemon dispatch goes through the same `resolve_selection`/profile resolution, and `Session::set_config` installs each turn's resolved config.
- **Session policy.** `Tracker` keeps a `SegmentPolicy`; `Session::build_outbound`, `dispatch_with`, `finish_done` and native response handling set it from `cfg`/`turn_config` before computing arming, activation, cadence, trigger or target. Thus defaults are exactly the old constants, while profile changes (including between turns on one session) govern the next turn's checks; `Session::segment_policy` prefers the committed turn config over the host snapshot.
- **Retention parsing.** `segment_retention` is kept as raw TOML in `AiFile`; `from_toml_str_checked` validates string type and spelling before constructing `AiProviders`, while the tolerant parser falls back to `keep`. `SegmentRetention::parse` accepts `keep`, `with-session`, and `days:N` only for a nonempty all-digit positive u64, returning an error naming `segment_retention`. `AiConfig` carries both `segment_retention` and `log_dir` from resolution.
- **Shared sweep and cleanup.** The process-global live registry registers each `Session` id at construction and unregisters at drop; directories whose name equals or ends with `-<live-id>` are exempt. `Session::set_config` calls `setup_segment_retention` for `days:N` only; `sweep_old_segment_files` reads only direct non-symlink directories under the sessions root, compares each session directory's own `modified()` time against `now - N days` strictly, and calls `remove_segment_files_in` on its `segments/` child, which removes only regular files and never touches `events.jsonl`, `payloads/`, other files or directories. `sweep_old_segment_files(root, days, now)` is injectable for tests. The daemon `serve()` also runs the shared setup sweep at process startup. `keep` never scans; `with-session` removes `segments/` regular files in `Session::drop` only (not reset/reset-turn paths), while logs remain. Live daemon retained sessions remain registered until close/expiry/shutdown drop.

## Verification

Windows native only; no WSL/Linux commands, builds or tests were run. Scratch logs were removed after recording counts.

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 714 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 23 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_session`: exit 0; 11 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 94 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 54 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 216 passed, 0 failed, 3 ignored (pre-existing ignored tests).
- `cargo check --manifest-path tui/Cargo.toml --all-targets`: exit 0.
- `git diff --check`: exit 0.
- Not run: Linux/macOS builds/tests (standing Windows-only rule; reviewer verifies separately), untouched CLI integration suites not named in the scope; tests requiring a non-Windows platform are not run here.

## Left over

- No known functional leftovers. Part 3 display work was out of scope and unchanged; the closing commit is on `feat/parallel-execution` and pushed as requested.

## Original prompt
