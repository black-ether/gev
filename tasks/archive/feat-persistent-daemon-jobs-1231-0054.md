Agent: Codex
Start time: 2026-12-31T00:54:22+08:00
End time: 2026-12-31T01:20:28+08:00

- Outcome: Slices 5 and 6 completed on `feat/daemon-jobs` in two commits for delivery to `origin/feat/daemon-jobs`. The closing commit archives the task record with all task changes.

## Requirements checklist

- [x] Confirm Part 2 focused results and Jojo's Windows terminal-close acceptance.
- [x] Slice 5. Persist the registry.
- [x] Slice 6. Add the native schedule tool.
- [x] Run the focused Windows-native checks and record the independent Linux handoff.
- [x] Commit each slice for delivery to `origin/feat/daemon-jobs`.

## What changed

- Protocol 14 persists the in-memory registry as version 1 of `daemon-jobs.json`. Shutdown reports retained pending jobs.
- Embedded one-shot asks can advertise the native `schedule(delay, action)` function independently of shell. The registry-backed `schedule_tool` profile toggle defaults to true and uses the existing `gev config list`, `set`, and `unset` commands.

## How

- A lifetime owner sidecar protects recovery and playback across daemon processes. Registry mutations publish only after the atomic replacement, and a write failure pauses subsequent mutations while committed records remain readable. The worker requires confirmed durability before starting playback.
- The engine pins the advertised tool set for the turn. It drains one schedule submission at a time in provider order alongside the existing shell batch, with the same result wire and recording formats. Embedded CLI hosts share one submit path with `gev jobs add` and render the same receipt on stderr, except in quiet mode.

## Verification

- The focused Part 2 Windows checks passed at `2340df7`. The terminal-close smoke check reached `done` after the launcher exited with SFX off and found no daemon main window during sampling. At the initial checkpoint inspection the branch matched origin and no `gev.exe` process was running.
- Jojo confirmed audible terminal-close acceptance and reported Ether and Hana also accepted Part 2. The protocol 13 daemon at acceptance was stopped successfully using its own release executable before building protocol 14.
- Found the full Slice 6 requirements and Linux handoff in the companion Part 3 plan.
- Windows MSVC release baseline at `2340df7` from `cargo build --release --manifest-path cli/Cargo.toml` was 13,111,808 bytes.
- Slice 5 on Windows MSVC:
  - `cargo test --manifest-path cli/Cargo.toml --bin gev daemon::jobs::tests` passed 9 tests. The stub clock and player covered the exact expiry boundary, interrupted recovery, durable claims, and storage failure outcomes.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_jobs_` passed 2 tests, including stable IDs, cancellation across restart and corrupt data failing readiness without replacement.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_control_submits_and_gets_jobs_during_an_active_ask` passed 1 test.
- Slice 6 on Windows MSVC:
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes schedule_` passed 2 tests. Both one-shot drivers negotiated schedule, returned the persisted ID in the model follow-up, and emitted a matching receipt where enabled. Tests also covered quiet mode, profile read/set/reset, explicit `--no-shell`, and a cold ordinary response.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev daemon::jobs::tests` passed 9 tests with shared delay and action validation.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_jobs_add_races_from_a_cold_config_root` passed 1 test with the shared submit path, including a daemon restart and durable cancellation.
  - `cargo test --manifest-path ai/Cargo.toml --test se1_shell_native schedule` passed 3 tests, covering mixed batch order, unavailable calls, cancellation, and an unconfirmed acknowledgement.
  - `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire schedule` passed 1 test for the function declaration and strict decoding.
  - `cargo test --manifest-path ai/Cargo.toml --lib resume_re_derives_shell_and_schedule_arguments` passed 1 test. `cargo test --manifest-path ai/Cargo.toml --lib registry_covers_every_profile_key_and_only_profile_keys` passed 1 test.
  - Initial builds identified fixture literals that needed the new fields. The initial profile test invoked a nonexistent `config get` subcommand and was corrected to assert the `config list --json` row.
- The identical Windows MSVC release build command produced 13,272,064 bytes on the final code, up 160,256 bytes from the Part 2 baseline.
- Final Windows terminal-close smoke check used `gev "play a tada sound in 10 seconds"` with a scripted local provider and `sfx = "off"` in an isolated config root. The launcher exited 9,857 ms before the deadline. One persisted job matched the stderr receipt and model result, and it reached `done` using the real Windows playback API. No new visible console window was sampled. The same release executable stopped the daemon and the scratch directory was removed.

## Left over

- Linux handoff: use the final pushed SHA with `cargo test --manifest-path cli/Cargo.toml --all-targets --no-fail-fast`, `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`, and `cargo check --manifest-path tui/Cargo.toml`. The verifier owns the detached startup, contention, mixed-protocol, cancellation, restart and crash recovery, and stubbed model round-trip checks on Linux. Real Linux playback depends on an available audio sink.
- Final manual confirmation of one audible tada and no console popup remains with Jojo. The automated terminal-close and playback API check passed.

## Original prompt


# Daemon jobs 3 of 3 — Persistence and native schedule tool

## Checkpoint

Continue `feat/daemon-jobs` after the focused Part 2 checks and Jojo’s Windows terminal-close acceptance pass. Implement slices 5–6, commit each slice, then stop and report. Use the implementer verification rules in Part 1. The independent Linux verification handoff is at the end of this prompt.

## Slice 5 — Persist the registry

- Bump the daemon protocol to 14. A client built for this slice must refuse an older daemon that would acknowledge a volatile job. Stop an older daemon with its own binary before upgrading. Keep the v13 job request/reply shapes and bump the shared wire version. The on-disk format has its own version.
- Store `{"schema_version":1,"jobs":[…]}` in `daemon-jobs.json` under the canonical config root. The daemon is the only writer. Hold a lifetime owner lock using `gev_ai::persist::acquire_lock_guard` with target `daemon-jobs.owner`, distinct from the transaction sidecar. This prevents separate Windows logons that share a config root from replaying the same jobs. Acquire the lock before loading records and report contention before readiness. Recovery, including a successful write of any repaired state, must finish before serving job commands or starting playback.
- A missing file is an empty registry. Reject unreadable files, unsupported versions, duplicate IDs, over-capacity snapshots and invalid record fields or state/timestamp combinations from Part 1. Validate the stored delay and the checked relation `due_at_ms = created_at_ms + delay_seconds × 1000`. Clock changes can affect observed fired and finished timestamps, so validate their presence by state. A recovery error fails startup with the path and reason in daemon diagnostics. Preserve the original file for recovery. Persist the accepted delay and absolute due time, never an `Instant`. Keep the existing bounds and terminal-entry eviction rule.
- Serialize writes under the jobs lock using `gev_ai::persist::transact_bytes`. Persist each mutation before publishing its new in-memory state or acknowledging it. This covers submit with any eviction, cancel, attempt claim, and completion. A pre-commit failure leaves the previous snapshot authoritative. If `PostCommitDurability` says replacement committed, publish the committed snapshot and report `commit_unconfirmed` rather than claiming the operation was rolled back. Include the affected ID in a submit error when it is known. On any storage write failure, pause new job claims and refuse further job mutations until restart. Log the reason, retain read access to the last committed snapshot, and leave AI turns available. A failed completion write still clears the in-process playback-active flag so the daemon can stop and recover. Use `storage_error` for other storage failures. Do not retry a playback side effect.
- Use one wall-clock reading at load. Rebuild each future pending job’s monotonic deadline from the remaining wall-clock duration. A pending job overdue by less than 3,600,000 ms is eligible immediately, including a job due at that exact reading. At or beyond one hour overdue, mark it failed with `expired while daemon was stopped` and no fired time. Treat a saved running job as failed with `interrupted; playback outcome unknown`, and never replay it. Leave terminal records untouched. Fail startup if a future deadline cannot be represented. While running, timer waits use monotonic time.
- Durably commit pending → running before starting playback. This gives at most one playback attempt across a daemon process crash. A crash between the claim and the end of playback can leave a job unheard or its outcome unknown. Acknowledge completed cancel only after the cancelled state is durable. A successful stop includes `retained_pending_jobs` in the response and shows that count in the stop message. Stop still refuses while a sound is active. The daemon stays stopped until explicit start or an eligible wake request.

Use focused Windows-native tests for reload with the same IDs, the exact overdue boundary, interrupted running jobs, and pre-commit versus committed-but-unconfirmed storage failures. Check that an acknowledged cancel survives restart and that a corrupt snapshot fails readiness without changing its bytes. Use a stub clock and playback for these checks. Follow Flowork, commit and push when done.
