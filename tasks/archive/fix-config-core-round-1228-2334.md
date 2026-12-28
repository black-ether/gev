Agent: DeepSeek-V4.1-Flash-1214
Start time: 2026-12-28 23:34 +0800
End time: 2026-12-29 00:04 +0800

- Outcome: Fixed the config-core round blockers: detection is gated on a real host cache target (no loopback gating) with provider+model tagging and identity-change retry; page tiny-height rendering and terminal Drop restore are safe; inline edits protect dirty input on mouse actions and ignore wheel; model completion fetch is non-blocking with in-place failure/retry; profile picker can assign gev/editor and distinguishes assigned vs editing; named-only warnings cover provider/model/context_policy/system_prompt_extra; named profiles carry global sfx; CLI documents send one whole-file framing regardless of context_policy. All required Windows suites ran once; every target passed except the known pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` timing failure. Committed on feat/config-core; not pushed/merged and no CI dispatched.

## Requirements checklist

- [x] Fix lazy context detection consuming single-request test stub connections without weakening real detection semantics (no loopback gating; cache+detected comment; manual wins; Ollama min(trained, loaded)).
- [x] Tag detected context window with provider+model, apply only on match, reset `context_detection_attempted` on config identity change/first failure.
- [x] Guard tiny render heights in `config_ui` and restore terminal via Drop guard on panic; test tiny-height render.
- [x] Extend named-only warning/refusal under default profile to provider, model, context_policy in page, list, and set; leave applying materialised default limits/recording/temperature/markdown/quiet/explicit shell.
- [x] Page addendum: dirty protection for inline edits on mouse row click/double-click; ignore (or commit/cancel) wheel in InlineEdit; make model-completion fetch non-blocking with worker/channel, surface failure in place, allow retry.
- [x] Profile switcher assign action (gev profile use semantics; editor if cheap) and distinguish assigned vs editing profile in title/page.
- [x] Carry sfx setting through named-profile resolution (`resolve_profile_config` and `apply_profile_overrides`) with regression test.
- [x] CLI documents feed whole file content in one framing ignoring context_policy; update old framing tests; daemon document path matches embedded bytes.
- [x] Windows-native verification once each: ai full (lib + all integration targets), cli bin + 8 named targets, tui lib + every target, root rrg package; report per-target counts and verbatim failures (except known se3 interrupt timing).
- [x] Commit on feat/config-core; do not push or dispatch CI unless authorized (stop for Ether verification).

## What changed

- Detection (`ai/src/session.rs`, `ai/src/session/detection_tests.rs`): starts only when `config_path` carries a real cache target; pending result tagged with provider+model and applied only when current config matches; config identity tracked and attempted reset on provider/model change (including after failure); tests cover stale result reject, retry after switch, and no-target skip. The existing Ollama-min and cache/manual-wins core tests remain.
- Editor cache target (`tui/src/app.rs`, `tui/src/main.rs`, `tui/src/app/ai_panel/{config,selectors}.rs`): `config_path` is no longer stamped by panel resolution during tests; interactive `main` attaches `ai::ai_path()` as `ai_cache_path` and panel copies it onto resolved configs. Panel resolution equality tests see no `config_path`; unit test configs carry no detection target.
- Windows probe fixture (`ai/src/launch/windows/console_probe_tests.rs`): uses a rustc response file when the accumulated dependency `-L` command line would exceed the Windows CreateProcess length limit.
- Page (`cli/src/config_ui.rs`): minimum-size render guard (24x10) with a safe "terminal too small" message; `TerminalRestore` Drop guard restoring alternate screen/mouse/paste/focus/raw/cursor on error/panic/normal exit; inline edits track original/dirty input, mouse row click and double-click confirm discard before losing edits, wheel is ignored in InlineEdit; model `/models` lookup runs on a worker thread over a channel with polled delivery, in-place loading/failure/suggestion lines, stale-token rejection and Ctrl+R retry; profile picker has `u` (gev) and `e` (editor) assignment through `ai::aistate::transact_state` with `SetProfileAssignment`, markers for assigned/editing/editor-assigned, and non-assigned title names the gev assignment; named-only warnings show while editing all warned keys under default; `run_config_page` passes the state path.
- Default-profile warnings (`ai/src/settings.rs`, `cli/src/config_cmd.rs`, `cli/tests/cli_model.rs`): shared `default_profile_warning_for_key` covers provider, model, system_prompt_extra and context_policy; list/set/page use it; tests cover all four.
- Named-profile sfx (`ai/src/profile.rs`): both named resolution paths copy `merged.sfx`; regression test covers default, named resolve, and provider override.
- CLI documents (`cli/src/document.rs`, `cli/src/daemon.rs`, `cli/src/tests.rs`, `cli/tests/cli_pipes.rs`): embedded and daemon document paths now send one `view_context_message` whole-file framing regardless of `context_policy`; old policy framing tests updated to pin that; daemon assembly equality test updated.

## How

Detection is gated by the host-supplied cache path, not by network address; its worker still fetches `/models` (and Ollama `/api/show` + `/api/ps`) beside requests, still never blocks the ask, and core cache logic remains the sole writer. The editor only attaches the real config path from its interactive entry point. The page keeps its state machine headless-testable: mouse actions route through the same dirty confirmation as keyboard discard, model fetch result application checks the request token and current edit, and profile assignment writes through the shared state transaction rather than retargeting anything implicitly. CLI document framing delegates to the existing plain-view builder once for every policy.

## Verification

Windows-native full suites run once after the implementation commit `a7ff214`, default parallel harness, `--no-fail-fast` (shared repo target):

- `cargo test --manifest-path ai/Cargo.toml --no-fail-fast` — exit 0:
  - lib: **772 passed, 0 failed, 0 ignored**.
  - ai_client: 13 passed; ai_host_proof: 5; ai_native_wire: 21; ai_real_provider: 2; ai_session: 11; ai_stored: 3; c1_downgrade_gate: 1; context_segments: 61; se1_collector_memory: 1; se1_collector_perf: 0 passed, 1 ignored; se1_embedded_log: 6; se1_shell_collector: 8; se1_shell_collector_native: 5; se1_shell_context_bound: 6; se1_shell_custody: 5; se1_shell_events: 3; se1_shell_file_tracking: 6; se1_shell_foundation: 15; se1_shell_limits: 9; se1_shell_logger_attachment: 5; se1_shell_native: 7; se1_shell_parallel: 10; se1_shell_parallel_spool: 4; se1_shell_raw_output: 5; se1_shell_recording: 2; se1_shell_turn_summary: 2; se1_shell_windows: 2; se2b3_windows: 5; se2a1_unix, se2a1_unix_probes, se2a1_unix_reclamation, se2a2_unix, se2a3_unix, se2h2_unix, se2h3a_macos_probes, se2h3b_linux, se2h3b_macos, se3_a_admission: 0 passed (platform-gated). All 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --no-fail-fast` — exit 101 only for the known se3 target failure:
  - bin `gev`: **287 passed, 0 failed, 3 ignored**; cli_ask: 40 passed; cli_command: 11; cli_delegate: 26; cli_model: 6; cli_pipes: 54; cli_recovery: 1; cli_setup: 3; se3_embedded: **77 passed, 1 failed, 0 ignored**.
  - Known pre-existing failure verbatim:
    ```
    ---- interrupt_guard_restores_the_previous_handler stdout ----

    thread 'interrupt_guard_restores_the_previous_handler' (23564) panicked at tests\se3_embedded.rs:118:5:

    thread 'child' (32684) panicked at tests\..\src\..\tests\support\se3_cases.rs:127:9:
    assertion failed: start.elapsed() < Duration::from_secs(10)
    ```
- `cargo test --manifest-path tui/Cargo.toml --no-fail-fast` — exit 0: lib **715 passed, 0 failed, 0 ignored**; main bin 7 passed; ai_a7a 5; golden 2; highlight 9; state_cli 2. All 0 failed.
- `cargo test --no-fail-fast` (root rrg package) — exit 0: lib **197 passed, 0 failed, 0 ignored**; main bin 0; cli 46 passed; extraction_comments 9; extraction_stats 3; property 4; snapshots 2. All 0 failed.

No other failures; no WSL/Linux runs. `cargo check --manifest-path cli/Cargo.toml --all-targets` and `cargo check --manifest-path tui/Cargo.toml --all-targets` were clean. Dependency closure check showed only the approved `ratatui-core` and `ratatui-crossterm` ratatui-family crates in gev-cli (no rrg/tree-sitter/syntect).

## Left over

- The known pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` Windows timing failure remains (named above; not chased per prompt).
- Out-of-scope items remain untouched: gev model retirement/key entry, thinking level, RAM/CPU caps, editor/gevh settings surfaces.
- Work is committed on `feat/config-core` at `a7ff214` plus the closing record commit; not pushed, merged, or dispatched to CI (stopped for Ether verification).

## Original prompt
Follow Flowork
config-core fix round (Hana NOT-YET + Jojo notes)
Branch: feat/config-core at dadae98. Hana reviewed: NOT-YET (narrow), three
blockers plus page addendum. Full CI run 52312692785 failed test jobs on all
four platforms (mass deterministic failures, cause below). Fix everything in
this prompt, then stop for Ether verification. Do not merge, do not dispatch CI.
1. Lazy detection eats stub connections (CI mass failure — root cause proven)
start_context_detection_if_needed fires the /models fetch alongside round 1.
Against single-request stub servers it consumes the one connection; the chat
request resets, answers never arrive (tui 69 failed locally, ai/cli targets
similarly). Ether's deferred-start experiment (fire after first response)
cut tui to 11 failed but multi-turn tests still lose stub connections, and
detection tests expect arming by round 2.
Required outcome: full test suites green on every target without weakening
detection semantics for real endpoints. Acceptable shapes: gate detection on a
real cache target that test configs don't carry (note: editor panel stamps the
real config_path even in tests — that stamp is part of the problem), and/or
teach detection's own fixtures to answer /models. Do not gate on loopback
addresses. Detection must still: never block/fail the ask, cache with detected
comment, manual entry wins, Ollama min(trained, loaded).
2. Hana B3 — detection lands on wrong model
Worker captures turn-1 cfg; absorb_context_detection applies the window to
whatever config currently holds if its window is None. Tag the result with
provider+model, apply only on match. context_detection_attempted is once per
Session: after a provider/model switch (or first failure) the new model never
gets detected — reset attempted on config identity change.
3. Hana B1 — tiny terminal panics, terminal not restored
layout() in cli/src/config_ui.rs sets rule_y = inner.y + 2 regardless of
height; at height ≤3 draw_rule indexes outside the buffer and panics.
run_config_page has no panic guard, so raw/alternate/mouse-capture stay on.
Add a minimum-size guard in render and a Drop guard that restores the terminal
on panic. Test the tiny-height render.
4. Hana B2 — default profile silent no-ops
config set default provider|model|context_policy X writes materialised
profiles/default.toml, list shows source=profile, runtime default resolution
ignores all three silently. Only system_prompt_extra warns. Extend the
named-only warning/refusal to provider, model, context_policy under default
(same treatment as system_prompt_extra), in page, list, and set. Limits,
recording, temperature, markdown, quiet, explicit shell from materialised
default do apply — leave those.
5. Hana page addendum
Inline edit + mouse: clicking another row silently discards typed input;
  double-clicking the row being edited rebuilds from stored value. Add dirty
  protection consistent with LongText discard confirmation.
Wheel scroll during inline edit moves selection while edit targets the
  original key. Ignore scroll in InlineEdit, or cancel/commit first.
Model-completion fetch is synchronous on the UI thread: blocks all keys
  including Esc/Ctrl-C, failure swallowed, no retry that edit session. Make it
  non-blocking (worker + channel, page stays responsive) and surface failure
  in place; allow retry.
6. Jojo note — profile assignment from the page
The page profile switcher only chooses which profile to EDIT. Jojo switched to
default, edited, expected asks to use it; still on agent, no discoverable way
to switch. Add an assign action in the switcher (use for gev; editor assignment
if cheap) and show assigned vs editing profile distinctly. Assignment semantics
unchanged (gev profile use <name>, per-frontend, never silently retargeted).
7. Jojo note — sfx under named profiles
Global sfx = "on" works under default, silent under agent. Root cause found:
named-profile resolution (resolve_profile_config and
apply_profile_overrides in ai/src/profile.rs) builds via config_for and
copies segment_retention/log_dir but never cfg.sfx = merged.sfx. Add it in
both paths plus a regression test.
8. Jojo note — CLI document asks ignore context_policy
--file/piped asks synthesize a numbered "view" and the three policies are
near-identical wrappings; folded adds a "reference only, no source attached"
note while the view contains every line. CLI documents should just feed the
whole file content in one framing, ignoring context_policy (it is an
editor-only setting: real folds + cursor target). No rrg involvement
(--file plain text since f1b80f5). Update tests that pin the old framing;
daemon document path must match embedded bytes.
Out of scope this round
gev model retirement (config page can't enter API keys / add providers yet —
later programme), thinking level, RAM/CPU caps, editor/gevh settings surfaces.
Verification (Windows-native only, named suites once, no WSL/Linux)
Cover EVERY test target — the subset trap caused both CI failures this round:
ai: lib + every integration target (cargo test --manifest-path ai/Cargo.toml)
cli: bin + cli_ask, cli_command, cli_delegate, cli_model, cli_pipes,
  cli_recovery, cli_setup, se3_embedded
tui: lib + every target
root rrg package
Known pre-existing failure, do not chase:
se3_embedded::interrupt_guard_restores_the_previous_handler timing.
Report per-target counts. Commit on feat/config-core, do not push until
Jojo says so (Ether pushes after Linux verification), or push if Jojo tells
you directly.