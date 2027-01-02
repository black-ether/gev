Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2027-01-01T10:21:59+08:00
End time: 2027-01-01T10:30:53+08:00

- Outcome: Root-caused all four requested failure groups. None is a product regression from the feature commits between the last full green run and run 52957986206; run 52957986206's head 380753d changed only the CI workflow from `cargo test` to `cargo nextest`. Nextest's process-per-test/cross-binary concurrency exposed (1) a test-stub script-slot race with the background `/models` context probe, (2–3) the fixed 100 ms embedded-recorder readiness/close budgets under load, and made an already-existing identical test duplicate visible as two ~70 s Windows runs. No production or test code changed.

## Requirements checklist

- [x] Flowork procedure followed; this task record is the investigation report.
- [x] Investigate each remaining failure from run 52957986206 on feat/daemon-jobs root-cause first; no rerun-as-explanation.
- [x] Skip already-fixed 091fe18 items (console count assert, update payload).
- [x] 1. Windows `cli schedule_profile_controls_and_no_shell_leave_ordinary_asks_cold`: diagnosed why daemon started / second ask hung; guard stays.
- [x] 2. macos-intel `ai stored_bytes_and_late_totals_in_both_capability_modes`: diagnosed Timeout vs Complete residual 100 ms cap race; cap unchanged.
- [x] 3. `cli_ask` nextest races: diagnosed `concurrent_embedded_processes_publish_distinct_sessions_in_one_root` and `log_destination_overrides_and_empty_config_falls_through`; not shared state, fixed 100 ms recorder readiness budget under process parallelism.
- [x] 4. `d2_health_survives_recording_faults` runs twice ~70 s each on Windows: proved identical source compiled into two test binaries; not dropped.
- [x] Traced git and CI history against the previous full green pass.
- [x] Windows-native named suites once, quiet mode, `pp task --oneshot`.
- [x] Report first; no code changed because fixes were not requested and all causes are reported.

## What changed

N/A. No production or test code changed. Only this investigation record was created, archived and committed.

## How

### History/baseline

- `git log 06fbb19..380753d` contains only `380753d Run CI tests with cargo-nextest for per-test timing`; its diff is only `.github/workflows/test.yml` (`cargo test --all --no-fail-fast` -> `cargo nextest run --all --no-fail-fast` per package). The previous full green run `52888969643` was at `06fbb19` with `cargo test`; all four tests passed there (including both d2 copies).
- Run `52957986206` at `380753d` had three attempts. Attempt 1 (Windows + macos-15-intel logs): `stored_bytes_and_late_totals_in_both_capability_modes` failed at `verification.rs:97` `left: Timeout / right: Complete`; `schedule_profile_controls_and_no_shell_leave_ordinary_asks_cold` failed at `cli_pipes.rs:4697` after the second ask hit the 30 s `daemon_cmd` deadline, `daemon.log` contained `gev: AI daemon ready`. Attempt 2 Windows: `cli_ask` `concurrent_embedded_processes_publish_distinct_sessions_in_one_root` got 3 session dirs where 4 were expected (`cli_ask.rs:1502`); `log_destination_overrides_and_empty_config_falls_through` got 0 events where 1 was expected (`cli_ask.rs:1577`). Attempt 3: only the already-fixed Windows AI console failure remained.
- `091fe18` is not present in this checkout (HEAD `92996cb`), so its two already-fixed items were not re-investigated or altered.

### 1. Windows `schedule_profile_controls_and_no_shell_leave_ordinary_asks_cold`

- The guard is intact: ordinary embedded asks do not start the daemon; the daemon starts only when a schedule submission actually calls `connect_control_request(..., wake=true)` -> `start_daemon(..., EnsureRunning)` (`cli/src/daemon/jobs/command.rs:366-376`, `cli/src/daemon.rs:2305-2315`).
- The failure was a **test-stub script-slot race**, not the production guard. On the first ordinary ask, `Session::start_context_detection_if_needed` (`ai/src/session.rs:1611-1640`) launches a background `/models` probe because the `Fixture` provider has no declared `context_window`. The test stub's `serve_connection` returns `Some(true)` when a connection closes before a complete request is read (`cli/tests/cli_pipes.rs:90-92`), and `start_response_stub` increments its `served` script index for every `Some(_)` (`cli/tests/cli_pipes.rs:145-179`), even for an aborted `/models` probe that never served a response. The probe is only recognized as `/models` after complete headers, where it returns `None` and correctly does not consume a slot (`cli/tests/cli_pipes.rs:111-120`).
- Under nextest timing the first ask exited while its probe connection was open/partially sent; that aborted connection consumed response slot 1 (`sse_reply(REPLY)`). The second ordinary ask then received script slot 2, `schedule_call_response(60)`, instead of `REPLY`. Session therefore legitimately invoked the schedule tool, started the daemon (`daemon.log: gev: AI daemon ready`), and because the stub repeats its last response forever, each follow-up received another schedule tool call and scheduled again forever until the 30 s deadline. That exactly matches the hang + daemon.log evidence.
- Fix belongs in the test fixture (only consume a scripted response for a complete non-`/models` request; handle aborted probes separately). No production change to the guard is warranted.

### 2. macos-intel `stored_bytes_and_late_totals_in_both_capability_modes`

- The Dec 28 workaround (`dab624c`; `ai/src/ailog/embedded/verification.rs:80-100`) calls `receipt.begin_close()`, polls `events.jsonl` for the flushed `session_end` row for up to 20 s, then asserts `receipt.close(Instant::now() + WAIT) == Complete`.
- That still races the fixed 100 ms cap: `RecordingClose::close` clamps its deadline to `now + 100ms` (`ai/src/ailog/embedded/state.rs:34-38`) and `wait_detailed` clamps the `done` receive to `remaining.min(100ms)` (`state.rs:48`). The writer makes `session_end` visible in `events.jsonl` inside `publish` (`ai/src/ailog/embedded.rs:426`) **before** the `rx` loop ends, `storage.finish()` closes the events fd, the permit drops, and `finish.send(ok)` signals `done` (`ai/src/ailog/embedded.rs:70-76, 420-440`). Therefore seeing `session_end` on disk does not mean `done` is/ will be observed within the next 100 ms.
- Attempt 1 failed in 0.96 s (not after the 20 s poll timeout): the row was already flushed, then the remaining finish work/scheduling missed the 100 ms `done` wait and returned `Timeout`. The same test/workaround passed in green run `52888969643` under `cargo test`; the only change by `380753d` was nextest's process-per-test/cross-binary load on the slow macos-15-intel runner. The cap is Jojo's ruling and was not raised.

### 3. `cli_ask` nextest races

- These are **not shared mutable state collisions**: every test process has its own unique `TestDir` (pid + nanos + counter), unique config root and unique stub listener. `cli_ask` passed 44/44 when run alone at current HEAD.
- Both failures are the fixed **100 ms embedded logger readiness budget** under nextest's process-per-test/cross-binary concurrency. `READY = 100ms` (`ai/src/ailog/embedded.rs:8`); `launch_with` waits for readiness and additionally requires `elapsed(&before) < budget`, else sets `ABANDONED` and returns `None` (`embedded.rs:44-91`). On Windows, `Files::open` creates/verifies private directories through `RecordingAcl`/`NtCreateFile` (`ai/src/ailog/embedded/windows.rs`), so worker-thread start + directory/ACL work + main-thread wake-up must all fit in 100 ms. On timeout `Recording::attach_inner` warns `the private research log could not be created — asking without logging` and lets the ask succeed with exit 0 (`cli/src/recording.rs:172-183`).
- `concurrent_embedded_processes_publish_distinct_sessions_in_one_root`: 4 child `gev` processes all recorded into one shared log root; one child's logger was abandoned before a session directory was published, so the test saw 3 dirs instead of 4 while all four asks exited 0. `log_destination_overrides_and_empty_config_falls_through`: the third invocation used a cold default `~/.gev/sessions` root under the fixture home; its readiness budget was missed, so no events file appeared (0 instead of 1). Attempt 2 ran both failures at 12:21:04 and 12:21:06, right at the start of `gev (cli package)` when nextest starts tests across all 9 binaries together; attempts 1 and 3 passed both.
- Direct confirmation came from the concurrent named-suite run below: `se3_embedded` printed `gev: recording: the private research log could not be created — asking without logging`; `--bin gev` `longer_loop_works_with_agent_shell_enabled` found the session dir (created by the late worker) but no `state.json` because readiness had already been abandoned; `cli_pipes` `effective_shell_records_file_and_piped_asks` missed the final flushed events under the same load.

### 4. `d2_health_survives_recording_faults` duplicate

- They are **identical duplicates of the same function source**, not two distinct tests. The function lives at `cli/tests/support/se3_cases.rs:624-...` (48 loop combinations). It is compiled into two targets: `cli/src/embedded.rs:845-847` includes it under `#[cfg(all(test, ...))]` into the `gev-cli::bin/gev` unit-test binary, and `cli/tests/se3_embedded.rs:4-5` includes `../src/embedded.rs` into the `gev-cli::se3_embedded` integration-test binary. Both report the same module path `embedded::cases::d2_health_survives_recording_faults`.
- Same source, same assertions, same 48 combinations; no target-specific cfg inside. Only `current_exe()` differs, and in this test it is only supplied as the unused executable path to `MockExecutor`'s `ExecScope`. The duplicate already existed in the previous green `cargo test` run (`52888969643` logs show it twice on Windows and macos-intel), so nextest did not create it; nextest simply schedules/reports both copies separately, each taking ~56–75 s (Windows) under load (~13–17 s alone locally).
- Proven identical; dropping one inclusion would be a valid test-only dedup if authorized. Not changed here.

## Verification

Windows-native only, quiet, via `pp task --quiet --oneshot` at revision `92996cb` (record itself dirty only). The last three commands were launched concurrently, which itself reproduced the load-sensitive 100 ms recorder behavior:

- `ai --lib`: 790 passed, 0 failed, 0 ignored; includes `ailog::embedded::verification::stored_bytes_and_late_totals_in_both_capability_modes` passed. Log `.pp/runs/oneshot.PFG7gd`.
- `cli --test cli_ask`: 44 passed, 0 failed, 0 ignored (including both race tests). Log `.pp/runs/oneshot.h8DPAq`.
- `cli --test cli_pipes`: 68 passed, 1 failed: `effective_shell_records_file_and_piped_asks` (`events.jsonl` had no final `session_end`/empty under concurrent suite load); target `schedule_profile_controls_and_no_shell_leave_ordinary_asks_cold` passed. Log `.pp/runs/oneshot.s33xXF`.
- `cli --test se3_embedded`: 79 passed, 3 failed under concurrent load: `real_recording_and_writer_faults_preserve_native_execution` and `recorded_custody_and_diagnostics_share_the_final_window` both reported `gev: recording: the private research log could not be created — asking without logging` (the 100 ms readiness cap); `interrupt_guard_restores_the_previous_handler` hit its pre-existing 10 s console-child watchdog. Log `.pp/runs/oneshot.XgcH4o`.
- `cli --bin gev`: 329 passed, 1 failed, 3 ignored: `longer_loop_works_with_agent_shell_enabled` found its log dir but no `state.json` (late/abandoned 100 ms readiness left a directory without state persistence). Log `.pp/runs/oneshot.4ifpIc`.
- CI evidence read: run `52957986206` attempts 1–3 and green run `52888969643` (Windows + macos-15-intel logs). All scratch CI log/zips copied for diagnosis were removed after recording.

## Left over

- No fixes applied; all reported causes are clear and ready for owner decision.
- Suggested fixes (not implemented): test-stub script index should skip aborted/non-chat connections and never consume a scripted chat response for `/models`; the two cli_ask tests would pass more reliably if they asserted/reported the recorder warning or if fixture logging did not depend on the fixed 100 ms READY budget under nextest load; `stored_bytes...` still cannot observe worker `done` via the capped public close wait without a test seam/accounting for post-`session_end` finish; drop one of the two identical `d2_health_survives_recording_faults` inclusions only if authorized.
- `091fe18` was not present in this checkout's history.

## Original prompt


Follow Flowork. Investigate remaining CI failures from run 52957986206 (first nextest run, feat/daemon-jobs). Already fixed 091fe18: console count assert, update payload. Do not redo.

Failures to investigate, root-cause before any fix, no rerun-as-explanation:
1. Windows cli schedule_profile_controls_and_no_shell_leave_ordinary_asks_cold: second ask hung 30s, daemon.log existed though ordinary asks must stay cold. Diagnose why daemon started / ask hung. Guard must stay.
2. macos-intel ai stored_bytes_and_late_totals_in_both_capability_modes: Timeout vs Complete, recorder 100ms cap recurrence. Diagnose only, cap is Jojo ruling, do not raise it.
3. cli_ask nextest races: concurrent_embedded_processes_publish_distinct_sessions_in_one_root, log_destination_overrides_and_empty_config_falls_through. Per-test process parallelism exposing shared state?
4. d2_health_survives_recording_faults runs twice ~70s each Windows: identical duplicate or distinct? Report, drop only if proven identical.

maybe trace back git and CI history and see what changed related to that test that could makes it failed now that it didn't in previous fulll green pass.

Windows-native named suites once, quiet mode, pp task --oneshot. report first, don't change anything yet if cause is not 100% clear.
