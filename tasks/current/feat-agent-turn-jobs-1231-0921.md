Agent: Codex
Start time: 2026-12-31 09:21:24 +08:00
End time:

- Outcome:

## Requirements checklist

- [x] Support a mutually exclusive scheduled prompt action with a 32 KiB limit and fire-time SHELL authorization.
- [x] Run agent jobs headlessly through the shared daemon permit with the pinned submission context, current profile configuration, and the job ID.
- [x] Show the global `daemon_provider_keys` switch in settings, default it to on, and re-read it at every agent job's fire time.
- [x] Read configured stored provider keys inside the daemon only, require an explicit `max_runs`, and fail with `provider_auth` when disabled or when a provider relies on an environment variable.
- [x] Verify the enabled and disabled credential paths and check that job records, shell inputs, reports, daemon logs, and daemon IPC carry no retrieved key.
- [x] Persist the final answer and outcome before publishing the report path and completed state.
- [ ] Verify the scheduling and reporting paths on Windows, record the release size comparison, and account for toast acceptance.

## What changed

The native schedule tool now accepts a prompt for future agent work. The job listing shows the agent action and its report path. Snapshot schema v3 carries the new action and continues reading v1 and v2 snapshots. The daemon control protocol is v16.

Settings shows the global `daemon_provider_keys` switch, which defaults to on. Keyed turns require `interval` with an explicit `max_runs`. A limit of one schedules a single keyed turn. Environment-variable providers fail with a provider-auth reason.

## How

Agent jobs use the shared daemon turn driver and execution permit. A due job stays pending while the permit is busy. A completed attempt writes its own JSON report before the registry publishes the result.

Foreground daemon requests retain their keyless gate. The approved setting grants stored-provider access only to scheduled agent turns, through the daemon's local gevcard backend. The agent environment excludes configured credential variables and secret-shaped names, even when the submitting profile permits them for interactive shell use.

The switch is checked after the job claims the execution permit and before opening the store. Keyed turns keep intermediate content out of checkpoints and shell spill files. The execution guard refuses commands and paths containing a registered key, filters matching environment values, and redacts the final report. The shell otherwise retains its ordinary user permissions.

## Verification

Baseline at `f6032b9`: the Windows release `gev.exe` measured 13,507,072 bytes from `cargo build --manifest-path cli/Cargo.toml --release --locked --bin gev`.

Focused Windows tests covered strict prompt decoding, admission while busy, current-profile resolution, the pinned working directory, agent self-cancellation, credential filtering, explicit keyed-provider refusal for repeats, an unwritable report directory, and report lookup after daemon restart.

The stored-key fixture rotated its credential after the submitting process exited. With the default on setting, only the daemon's provider requests used the replacement key. A reflected key was refused as shell input and redacted from the report. The test checked the snapshot, listing, and daemon log for leaks. Turning the setting off before fire prevented a provider request, as did an environment-variable provider and a missing run cap.

## Left over

## Original prompt
