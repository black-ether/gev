Agent: Codex
Start time: 2026-12-31T00:30:14+08:00
End time: 2026-12-31T00:48:37+08:00

- Outcome: Slices 3 and 4 completed in separate commits on `feat/daemon-jobs` for delivery to `origin/feat/daemon-jobs`. The closing commit contains all task changes.

## Requirements checklist

- [x] Confirm Ether's Part 1 review and stop any Part 1 daemon with its matching binary.
- [x] Slice 3. Run due jobs and add the CLI.
- [x] Slice 4. List and cancel.
- [x] Run the focused Windows-native checks and report Jojo's terminal-close acceptance separately.
- [x] Commit each slice.

## What changed

- Slice 3 introduces protocol 13, one daemon-owned scheduler, scheduled tada playback, and `gev jobs add`.
- Slice 4 adds ordered snapshots and idempotent cancellation to the job control protocol and CLI. List and cancel use an existing daemon.

## How

- The registry serializes worker claims and shutdown. The worker waits on a condition variable and a monotonic deadline, then runs the synchronous playback attempt outside the registry lock.
- Pending cancellation and playback claims share the registry lock. A winning playback claim returns `too_late` with the current state on a cancel request and refuses shutdown while the sound is active.

## Verification

- Ether accepted Part 1 at `ada7b27`. The Windows process check found no running `gev.exe` before building Part 2.
- Windows MSVC, `cargo test --manifest-path cli/Cargo.toml --bin gev daemon::jobs::tests` passed 4 tests. A gated stub verified due playback, success and failure snapshots, and startup gating.
- Windows MSVC, `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_jobs_add_races_from_a_cold_config_root` passed 1 test. Invalid inputs left the config root absent. Two valid submissions both succeeded with distinct IDs under one daemon and did not need provider configuration.
- On the final Slice 4 code, Windows MSVC:
  - `cargo test --manifest-path cli/Cargo.toml --bin gev daemon::jobs::tests` passed 6 tests, including both cancel and claim outcomes, control reads and shutdown refusal during gated playback, and list ordering.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_jobs_add_races_from_a_cold_config_root` passed 1 test, including stopped list and cancel, empty and nonempty lists, unknown IDs, and repeat cancel.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_control_submits_and_gets_jobs_during_an_active_ask` passed 1 test, including list and cancel while the ask held the execution permit.
- Windows terminal-close smoke check used an isolated config with `sfx = "off"` and a hidden launching shell. A single job scheduled for 12 seconds reached `done` via the real Windows playback API after the launching shell exited. The daemon had no main window in sampled process state. Manual confirmation of one audible tada and no visible console popup remains with Jojo.
- The fixtures and smoke check used isolated roots and stopped each daemon with its starting executable. The smoke check's scratch directory was removed. No running `gev.exe` remained.

## Left over

- Independent Linux verification, the broad mixed-version suite and repeated regression runs remain deferred until after Part 3. The focused Windows run did not exercise the Unix player backends. No shared engine changes or test runs were required.

## Original prompt


# Daemon jobs 2 of 3 — Tada, list and cancel

## Checkpoint
Follow Flowork
Continue `feat/daemon-jobs` after Ether reviews Part 1’s focused results. Use its Windows-native verification and reporting rules. Implement slices 3–4, commit each slice, then stop and report. Stop any Part 1 daemon with its matching binary before running the new build.

## Slice 3 — Run due jobs and add the CLI

- Bump the daemon protocol to 13 when the same submit operation starts promising an actual timer. A Part 2 client must get a version refusal from a Part 1 daemon, whose jobs are registered without a timer. Keep the Part 1 submit/get wire shapes and error representation. Define list and cancel in the v13 job schema. Until slice 4 implements them, return `unsupported_operation`.
- Give the daemon one scheduler worker and one condition variable for registry changes. Assign a monotonic `Instant` deadline at submission time, using the same accepted delay as the wall-clock due timestamp. Wait until the earliest pending deadline or a registry change. Reevaluate on wake. Break ties by `due_at_ms` and ID. When a job is due, atomically change pending to running and mark playback active under the registry lock. Release the lock before playing the sound. On completion, record done or failed and clear playback activity. Notify the worker after changes that can move the next deadline. Avoid a thread per job and leave the AI execution permit available for unrelated turns.
- Install the worker before declaring startup ready. Begin firing only after startup has completed, including writing daemon metadata. Reject `daemon stop` and therefore `restart` while playback is active. A successful shutdown claim prevents any further job claim or mutation. Pending jobs are still in memory in this part and are counted as discarded on stop.
- Add a scheduled-only playback function in `cli/src/sfx.rs` that reuses the existing synthesized tada clip. Leave interactive SFX behavior and its global `sfx` preference alone. On Windows, use synchronous memory playback with `PlaySoundW`, suppress default audio fallback, keep the WAV buffer alive through the call, and check the return value. The scheduler calls it without the TTY gate and without routing through the async buffer-leaking player. On macOS, run `afplay`. On Linux, use `paplay` with `aplay` as a fallback when `paplay` is missing. Use a unique temp WAV, null child stdio, and remove the file after the child has been reaped. Cap a Unix playback attempt at five seconds, then kill and reap the player. A missing player, failed spawn, timeout, or unsuccessful playback result marks the job failed with a short reason. `done` means the playback API or process reported success.
- Implement `gev jobs add --in <delay> --sound tada`. Accept decimal digits followed by one of `s`, `m` or `h`. Convert with checked arithmetic to the shared 1–86,400-second range. Reject duplicate or unknown arguments and invalid values before daemon contact. This command uses the shared wake path and needs neither `ai.toml` nor credentials. On acknowledged submission print exactly one stdout line, for example `gev: scheduled · tada in 10s · id <job-id>`. Render the accepted delay in seconds. If the transport fails after a submit may have reached the daemon, report that scheduling could not be confirmed and direct the caller to list the jobs. Do not resend the request.
- Route `jobs` as a built-in before extension aliases and include it in CLI help and the near-miss subcommand guard. An existing extension alias named `jobs` is shadowed. `gev -- jobs` remains available as a literal ask. Use exit 2 for usage and validation errors detected locally, and exit 1 for daemon or transport errors.

Run one cold-start CLI test against an empty config root without provider configuration. Check that an invalid add leaves the daemon stopped, then run two concurrent valid adds and observe distinct IDs under one daemon. Use a stub player to verify short-delay success and playback failure. For Jojo’s Windows acceptance, turn SFX off, schedule long enough to close the launching terminal, and confirm that exactly one tada plays without a console window appearing.

## Slice 4 — List and cancel

- Add `{"op":"list"}` and `{"op":"cancel","id":"<id>"}` to the v13 job control envelope. List returns `{"jobs":[…]}`. Cancel returns `{"job":{…}}` with the resulting snapshot. These are control operations and work while an AI turn is active.
- `gev jobs` lists entries ordered by `created_at_ms` and ID. Show ID, trigger (`after Ns`), action, state, and created, due, fired and finished times as labeled Unix milliseconds. Show `-` for missing times, and show the failure reason when present. Print `gev: no jobs` with exit 0 for an empty running daemon.
- `gev jobs cancel <id>` changes pending to cancelled under the same lock used for the worker claim. If cancel wins, there is no sound. If the worker wins, a running, done, or failed job returns `too_late` and its state with exit 1. An already cancelled job returns success without a change. Print `gev: cancelled · id <job-id>` on success. Unknown IDs use `not_found` and exit 1.
- List and cancel never start a daemon. If it is stopped, return exit 1 with `gev: AI daemon is not running`. This also means that Part 3 will have no offline cancellation. A pending job due at explicit restart can become too late to cancel as soon as the daemon resumes scheduling.

Reuse the slice 3 CLI and worker fixtures. Cover stopped list/cancel, empty and nonempty lists, unknown IDs, and repeat cancel. Gate the worker to cover both outcomes of cancel versus claim, control reads during playback, and stop refusal during playback. Report the focused results and the Windows terminal-close acceptance separately.
commit and push when the task is done.
