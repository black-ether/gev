Agent: Codex
Start time: 2026-12-31 09:21:24 +08:00
End time: 2026-12-31 09:58:22 +08:00

- Outcome: Completed locally on feat/daemon-jobs. Windows verification and the confirmed desktop toast passed. The task closes with a clean working tree.

## Requirements checklist

- [x] Support a mutually exclusive scheduled prompt action with a 32 KiB limit and fire-time SHELL authorization.
- [x] Run agent jobs headlessly through the shared daemon permit with the pinned submission context, current profile configuration, and the job ID.
- [x] Show the global `daemon_provider_keys` switch in settings, default it to on, and re-read it at every agent job's fire time.
- [x] Read configured stored provider keys inside the daemon only, require an explicit `max_runs`, and fail with `provider_auth` when disabled or when a provider relies on an environment variable.
- [x] Verify the enabled and disabled credential paths and check that job records, shell inputs, reports, daemon logs, and daemon IPC carry no retrieved key.
- [x] Persist the final answer and outcome before publishing the report path and completed state.
- [x] Verify the scheduling and reporting paths on Windows, record the release size comparison, and account for toast acceptance.

## What changed

The native schedule tool now accepts a prompt for future agent work. The job listing shows the agent action and its report path. Snapshot schema v3 carries the new action and continues reading v1 and v2 snapshots. The daemon control protocol is v16.

Settings shows the global `daemon_provider_keys` switch, which defaults to on. Keyed turns require `interval` with an explicit `max_runs`. A limit of one schedules a single keyed turn. Environment-variable providers fail with a provider-auth reason.

## How

Agent jobs use the shared daemon turn driver and execution permit. A due job stays pending while the permit is busy. A completed attempt writes its own JSON report before the registry publishes the result.

Foreground daemon requests retain their keyless gate. The approved setting grants stored-provider access only to scheduled agent turns, through the daemon's local gevcard backend. The agent environment excludes configured credential variables and secret-shaped names, even when the submitting profile permits them for interactive shell use.

The switch is checked after the job claims the execution permit and before opening the store. Keyed turns keep intermediate content out of checkpoints and shell spill files. The execution guard refuses commands and paths containing a registered key, filters matching environment values, and redacts the final report. The shell otherwise retains its ordinary user permissions.

## Verification

Baseline at `f6032b9`: the Windows release `gev.exe` measured 13,507,072 bytes from `cargo build --manifest-path cli/Cargo.toml --release --locked --bin gev`.

The same Windows release build at `b06915c` measured 13,595,648 bytes, an increase of 88,576 bytes.

Focused Windows tests covered strict prompt decoding, admission while busy, current-profile resolution, the pinned working directory, agent self-cancellation, credential filtering, explicit keyed-provider refusal for repeats, an unwritable report directory, and report lookup after daemon restart.

The stored-key fixture rotated its credential after the submitting process exited. With the default on setting, only the daemon's provider requests used the replacement key. A reflected key was refused as shell input and redacted from the report. The test checked the snapshot, listing, and daemon log for leaks. Turning the setting off before fire prevented a provider request, as did an environment-variable provider and a missing run cap.

Desktop acceptance used a scripted loopback provider after the cached Ollama models failed to emit a valid native schedule call. Job `86c14a23ab369afd` fired after 60 seconds, with the submitting process closed. It queried live GitHub CI, saved the completed/failure result in report `c2505ec56dec2d23.json`, and submitted the Windows toast. Jojo confirmed the retry banner. [CI run](https://github.com/black-ether/gev/actions/runs/52814592760)

Windows-native `cargo test --manifest-path <package>/Cargo.toml --locked --all --no-fail-fast` completed at `b06915c`. Every target had zero failures. A zero count with no ignored cases means the target contained no Windows tests.

| Package | Target | Passed | Ignored |
| --- | --- | ---: | ---: |
| gev-cli | `gev (bin)` | 324 | 3 |
| gev-cli | `cli_ask` | 43 | 0 |
| gev-cli | `cli_command` | 11 | 0 |
| gev-cli | `cli_delegate` | 26 | 0 |
| gev-cli | `cli_model` | 6 | 0 |
| gev-cli | `cli_pipes` | 66 | 0 |
| gev-cli | `cli_recovery` | 1 | 0 |
| gev-cli | `cli_setup` | 3 | 0 |
| gev-cli | `se3_embedded` | 82 | 0 |
| gev-ai | `lib` | 783 | 0 |
| gev-ai | `ai_client` | 13 | 0 |
| gev-ai | `ai_host_proof` | 5 | 0 |
| gev-ai | `ai_native_wire` | 22 | 0 |
| gev-ai | `ai_real_provider` | 2 | 0 |
| gev-ai | `ai_session` | 12 | 0 |
| gev-ai | `ai_stored` | 3 | 0 |
| gev-ai | `c1_downgrade_gate` | 1 | 0 |
| gev-ai | `context_segments` | 61 | 0 |
| gev-ai | `se1_collector_memory` | 1 | 0 |
| gev-ai | `se1_collector_perf` | 0 | 1 |
| gev-ai | `se1_embedded_log` | 6 | 0 |
| gev-ai | `se1_shell_collector` | 8 | 0 |
| gev-ai | `se1_shell_collector_native` | 5 | 0 |
| gev-ai | `se1_shell_context_bound` | 6 | 0 |
| gev-ai | `se1_shell_custody` | 5 | 0 |
| gev-ai | `se1_shell_events` | 3 | 0 |
| gev-ai | `se1_shell_file_tracking` | 6 | 0 |
| gev-ai | `se1_shell_foundation` | 15 | 0 |
| gev-ai | `se1_shell_limits` | 9 | 0 |
| gev-ai | `se1_shell_logger_attachment` | 5 | 0 |
| gev-ai | `se1_shell_native` | 10 | 0 |
| gev-ai | `se1_shell_parallel` | 10 | 0 |
| gev-ai | `se1_shell_parallel_spool` | 4 | 0 |
| gev-ai | `se1_shell_raw_output` | 5 | 0 |
| gev-ai | `se1_shell_recording` | 2 | 0 |
| gev-ai | `se1_shell_turn_summary` | 2 | 0 |
| gev-ai | `se1_shell_windows` | 2 | 0 |
| gev-ai | `se2a1_unix` | 0 | 0 |
| gev-ai | `se2a1_unix_probes` | 0 | 0 |
| gev-ai | `se2a1_unix_reclamation` | 0 | 0 |
| gev-ai | `se2a2_unix` | 0 | 0 |
| gev-ai | `se2a3_unix` | 0 | 0 |
| gev-ai | `se2b3_windows` | 5 | 0 |
| gev-ai | `se2h2_unix` | 0 | 0 |
| gev-ai | `se2h3a_macos_probes` | 0 | 0 |
| gev-ai | `se2h3b_linux` | 0 | 0 |
| gev-ai | `se2h3b_macos` | 0 | 0 |
| gev-ai | `se3_a_admission` | 4 | 0 |
| gev-ai | `doc-tests` | 0 | 0 |

## Left over

Windows is the verified platform for this slice. Full cross-platform CI is a separate milestone gate.

## Original prompt




go ahead a do slice 8 if there's nothing to discuss, follow Flowork procedural.
