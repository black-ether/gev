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
