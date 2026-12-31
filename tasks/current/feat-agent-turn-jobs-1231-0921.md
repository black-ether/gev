Agent: Codex
Start time: 2026-12-31 09:21:24 +08:00
End time:

- Outcome:

## Requirements checklist

- [x] Support a mutually exclusive scheduled prompt action with a 32 KiB limit and fire-time SHELL authorization.
- [x] Run agent jobs headlessly through the shared daemon permit with the pinned submission context, current profile configuration, and the job ID.
- [x] Keep daemon provider resolution keyless and end keyed agent jobs in Failed with an explicit provider-auth reason.
- [x] Persist the final answer and outcome before publishing the report path and completed state.
- [ ] Verify the scheduling and reporting paths on Windows, record the release size comparison, and account for toast acceptance.

## What changed

The native schedule tool now accepts a prompt for future agent work. The job listing shows the agent action and its report path. Snapshot schema v3 carries the new action and continues reading v1 and v2 snapshots. The daemon control protocol is v16.

## How

Agent jobs use the shared daemon turn driver and execution permit. A due job stays pending while the permit is busy. A completed attempt writes its own JSON report before the registry publishes the result.

The same keyless resolver serves foreground daemon turns and agent jobs. The agent environment excludes configured credential variables and secret-shaped names, even when the submitting profile permits them for interactive shell use. Credential alternatives were proposed for separate owner approval.

## Verification

Baseline at `f6032b9`: the Windows release `gev.exe` measured 13,507,072 bytes from `cargo build --manifest-path cli/Cargo.toml --release --locked --bin gev`.

The same command measured 13,584,384 bytes after Slice 8, an increase of 77,312 bytes.

Focused Windows tests covered strict prompt decoding, admission while busy, current-profile resolution, the pinned working directory, agent self-cancellation, credential filtering, explicit keyed-provider refusal for repeats, an unwritable report directory, and report lookup after daemon restart.

## Left over

## Original prompt
