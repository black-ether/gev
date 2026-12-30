Agent: Codex (GPT-6)
Start time: 2026-12-31T00:01:48+08:00
End time:

- Outcome:

## Requirements checklist

- [x] Slice 1 — Start the daemon on demand and verify launcher races, cold paths and endpoint classification.
- [ ] Slice 2 — Register and query jobs over control IPC and verify registry rules and execution independence.
- [ ] Commit each slice and stop after focused Windows-native verification.

## What changed

- Slice 1 reuses the detached launcher for authorized cold asks. Explicit start still refuses an existing daemon. Retained-session resume and existing-target commands keep their existing-daemon requirement.

## How

- Serialize launchers by canonical config root, gate both endpoints on written metadata, and confirm readiness through a compatible status response with matching metadata. Clean up a losing or failed child through its own process handle.

## Verification

Windows native, x86_64-pc-windows-msvc:

- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_concurrent_starts_report_success_once` — 1 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_cold_start_asks_dispatch_once_and_preserve_busy` — 1 passed. Verified one ready daemon and one remote dispatch, a Busy response, and cold embedded/resume behavior.
- `cargo test --manifest-path cli/Cargo.toml --bin gev daemon_endpoint_classifier_distinguishes_startup_from_errors` — 1 passed after fixing an initial test-only closure type inference error.

## Left over

## Original prompt
