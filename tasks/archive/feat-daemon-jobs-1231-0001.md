Agent: Codex (GPT-6)
Start time: 2026-12-31T00:01:48+08:00
End time: 2026-12-31T00:13:41+08:00

- Outcome: Slices 1 and 2 completed and committed on `feat/daemon-jobs`. The worktree is clean. No CI dispatch, merge, or push.

## Requirements checklist

- [x] Slice 1 — Start the daemon on demand and verify launcher races, cold paths and endpoint classification.
- [x] Slice 2 — Register and query jobs over control IPC and verify registry rules and execution independence.
- [x] Commit each slice and stop after focused Windows-native verification.

## What changed

- Slice 1 reuses the detached launcher for authorized cold asks. Explicit start still refuses an existing daemon. Retained-session resume and existing-target commands keep their existing-daemon requirement.

- Slice 2 bumps the protocol to 12 and adds control IPC submit/get, a bounded in-memory job registry, and pending-job counts on shutdown.

## How

- Serialize launchers by canonical config root, gate both endpoints on written metadata, and confirm readiness through a compatible status response with matching metadata. Clean up a losing or failed child through its own process handle.

- Use a daemon-owned jobs mutex for acceptance, eviction and transitions. Claim shutdown while holding that mutex and mark the registry as stopping before releasing it. Submit and get work while an ask holds the execution permit.
- Serialize metadata writes and removal with a metadata sidecar lock so a foreground daemon can publish its identity safely during launcher cleanup.

## Verification

Windows native, x86_64-pc-windows-msvc:

- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_concurrent_starts_report_success_once` — 1 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_cold_start_asks_dispatch_once_and_preserve_busy` — 1 passed. Verified one ready daemon and one remote dispatch, a Busy response, and cold embedded/resume behavior.
- `cargo test --manifest-path cli/Cargo.toml --bin gev daemon_endpoint_classifier_distinguishes_startup_from_errors` — 1 passed after fixing an initial test-only closure type inference error.

- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_control_submits_and_gets_jobs_during_an_active_ask` — 1 passed. Submit/get returned the same pending snapshot, the held ask finished, and stop reported one discarded pending job.
- `cargo test --manifest-path cli/Cargo.toml --bin gev daemon::jobs::tests` — 3 passed. Covered invalid requests, checked timing, exact IDs, capacity, terminal eviction, legal and rejected transitions, and reads and writes after a shutdown claim.

All five focused commands passed on the final code after the metadata coordination changes. Fixtures used isolated config roots and the starting binary for shutdown. Cargo reported existing warnings in unrelated code.

## Left over

- Later checkpoints add the job CLI, list/cancel, worker and playback behavior. Independent Linux verification, including the broader mixed-version suite and repeated regressions, is deferred until after Part 3. The shared engine target and release builds were outside the requested focused checks.

## Original prompt


# Daemon jobs 1 of 3 — Auto-start and job registry

## Checkpoint

Follow Flowork.
Continue `feat/daemon-jobs` in `C:\Users\ncode\scripts\gev`. The branch was already at `ec8ad43` on top of `530ca75` when this plan was revised. Keep the existing history and worktree changes. Implement slices 1–2, commit each slice, then stop and report. Run only the focused Windows-native checks named in each slice. Use filters such as `cargo test --manifest-path cli/Cargo.toml --test cli_pipes <filter>` and `cargo test --manifest-path cli/Cargo.toml --bin gev <filter>`. Use the corresponding `ai/Cargo.toml` target for the shared engine in Part 3. Reuse existing fixtures and report the commands and results. The independent Linux verifier owns broad suites and repeated regression runs after Part 3. Use isolated config roots and stop test daemons with the binary that started them, including on failure. No CI dispatch, merge, or push unless directly authorized.

The daemon is a mode of the `gev` binary. Use its authenticated local IPC, canonical config-root resolution, lifecycle, and detached launcher. Keep AI turns, retained sessions, detached executions, and scheduled jobs distinct. CI watch and arbitrary job actions are outside this plan.

## Slice 1 — Start the daemon on demand

- Wake on `gev --backend daemon`, `--detach`, and `--session new`. A retained-session resume (`--session <id>`), `--close-session`, `--attach`, and `--cancel-turn` only contact an existing daemon because their targets are in memory. Preserve existing argument conflicts and provider checks. An ordinary embedded ask makes no daemon connection. Part 2 uses the same wake path for job creation.
- Factor the current `daemon start` implementation into reusable launcher and readiness code with explicit manual-start and ensure-running behavior. Preserve Unix `setsid`, Windows detached process flags and standard-handle handling, null stdin, append log redirection, and child-owned metadata. Manual start still reports an already-running error. Automatic start is quiet on success and accepts an existing compatible daemon. Only create a missing config directory on a path authorized to start the daemon.
- Treat an absent endpoint as the startup trigger. On Unix, a missing or connection-refused socket can be stale. On Windows, a missing pipe is distinct from pipe contention (`WouldBlock`). Permission errors, an unresponsive endpoint, and protocol mismatch are errors. Preserve these distinctions in the status and connection helpers. Incompatible daemons must be stopped using their matching binary. Never auto-stop an existing daemon.
- Acquire a bounded per-canonical-root launcher lock using `gev_ai::persist::acquire_lock_guard` with target `daemon-start`, before stale metadata cleanup or opening `daemon.log`. Reprobe under the lock. Hold it through the startup result so other launchers wait without contending over the log. The transport bind still enforces single ownership of each endpoint, including foreground `--serve-ai`. If the launched child exits or another daemon wins the bind, allow a bounded readiness poll for the winner before reporting startup failure. Establish readiness from a compatible status response and matching `daemon.json` identity. Reuse the 10-second lifecycle polling budget and the existing per-I/O bounds. Clean up only the child launched by this call and metadata that still belongs to it. Leave launcher lock sidecars in place. Gate request dispatch until both endpoints are bound and metadata has been written. A pipe or socket that has already been bound is not itself readiness.
- After an absent connection and successful ensure-running, reconnect to the requested endpoint once. Start or reconnect only before sending a request. Preserve admission errors and transport errors once the request may have reached the server. The execution slot still admits one turn at a time, so a concurrent ask can receive the existing Busy response even when startup succeeded.

Run the existing explicit-start race test and a focused cold-start ask test with a keyless stub. Hold the admitted turn long enough to assert one ready daemon, one dispatched turn, and the normal Busy response from the other client. Check that an ordinary embedded ask and a retained-session resume leave a cold daemon stopped. Use focused classifier coverage for absent, busy, incompatible and unresponsive endpoints. Part 2 adds the end-to-end race with two successful requests.

## Slice 2 — Register and query jobs over control IPC

- Add a daemon-owned registry in `cli/src/daemon/jobs.rs`. Use a mutex to serialize registry mutations. Keep job state independent of the AI execution permit and put job operations on the existing control endpoint. At this slice, jobs stay pending for the life of the daemon.
- Use the existing length-prefixed JSON framing. Bump the daemon protocol from 11 to 12. Requests have the form `{"version":12,"job":{"op":"submit","delay_seconds":10,"action":"tada"}}` or `{"version":12,"job":{"op":"get","id":"<id>"}}`. Both return `{"job":{…}}`. Job errors return `{"error":"<message>","code":"<code>"}`. Use `invalid_job` for malformed fields or invalid values, `unsupported_operation` for unknown job operations, `not_found` for an unknown ID, `capacity` when all entries are live, and `stopping` for a write after shutdown has been claimed. Keep the existing version-refusal response. Validate the job object by operation, including unknown fields, before taking any action. Reserve `list` and `cancel` for Part 2.
- A job contains `id`, `delay_seconds`, `action`, `state`, `created_at_ms`, `due_at_ms`, `fired_at_ms`, `finished_at_ms`, and `error`. Times are unsigned Unix epoch milliseconds. The last three fields are nullable, and `error` holds a short reason only for a failed job. A pending record has neither a fired nor a finished time; running has only a fired time. Done has both. Cancelled has only a finished time. Failed has a finished time and may have a fired time. Allocate an opaque ID with the existing `new_session_id()` generator and check that it does not replace a registry entry. IDs are exact matches. Accept integer delays from 1 through 86,400 seconds and the exact action `tada`. Calculate due time at acceptance using checked arithmetic.
- Legal transitions are `pending → running → done/failed` and `pending → cancelled/failed`. The direct path to failed is reserved for expiry or deadline recovery. Set `fired_at_ms` when the worker claims the attempt, and `finished_at_ms` on entry to a terminal state. Terminal entries never transition again. The daemon returns snapshots of records.
- Limit the registry to 256 entries. When a valid submission would exceed the limit, evict the terminal record with the oldest `finished_at_ms`, breaking ties by ID. If every entry is pending or running, refuse the submission. Eviction and insertion are one mutation. List and query never prune records.
- Coordinate shutdown with the registry. Take the jobs lock before claiming the existing daemon lifecycle transition, and hold it through marking jobs as stopping. Submit, cancel and worker claims all check that same stopping state while holding the jobs lock. Reads can complete while the daemon is still answering. In Parts 1–2, include `discarded_pending_jobs` in the accepted stop response and show the count in the stop message. Preserve the existing retained-session and detached-execution shutdown behavior. An active sound will become a separate reason to refuse stop in Part 2.
- Keep production IPC to submit and get in this slice. Use one focused control IPC scenario for submit/get while an ask holds the execution permit. Exercise invalid inputs, capacity and legal/rejected transitions at registry level. Update the mixed-version fixtures to derive adjacent incompatible versions from the current version constant. The independent verifier runs the broad mixed-version suite.
