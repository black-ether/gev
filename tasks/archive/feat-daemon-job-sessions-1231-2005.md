Agent: Codex
Start time: 2026-12-31 19:58:14 +0800
End time: 2026-12-31 20:31:40 +0800

- Outcome: Completed locally on feat/daemon-jobs. Every daemon agent job attempt now records a normal gev session with job provenance, run/session links, usage, and honest incomplete states for crashes and recording failures. Verified with Windows-native named suites; commit and push completed.

## Requirements checklist

- [x] Check slice 8's existing recording: it wrote only a per-run JSON report, ran the daemon driver with logging off, and stored no session link or usage.
- [x] Record every daemon agent job run as a normal gev session (events.jsonl, meta, state), written as it runs so progress is visible, reusing existing CLI recording code.
- [x] One session per run, including repeat run number.
- [x] Link both ways: originating session ID -> job -> run sessions; CLI-added or unrecorded jobs have no originating session.
- [x] Session meta carries job id, run number, trigger, profile, cwd (also state and origin/run status fields).
- [x] Show latest session ID and run state in `gev jobs`; keep the report file and include the session ID in its JSON.
- [x] Record token usage per run, and cumulative usage on the job record.
- [x] Keys never appear in any recording or state file; state/meta, events, payload sidecars, reports, job records and listing were scanned with a keyed canary.
- [x] Crash or recording failure leaves an honest incomplete record; recording failure does not stop the job and its error is stored in the job record.
- [x] No retention/pruning; run sessions accumulate per run.
- [x] Test success, failure, repeat, crash, recording failure and key leakage on Windows-native named suites, using quiet mode.
- [x] Commit and push when done; CI not watched or polled.

## What changed

`ai/src/schedule.rs`, `ai/src/session/native.rs`: schedule submissions carry the originating recorded session ID (`None` for unrecorded asks), and the originating session logs a `job_scheduled` event with the job ID.

`ai/src/ailog/embedded/state.rs`, `cli/src/recording.rs`, `cli/src/session_driver.rs`: reused the CLI embedded recording path for job runs, with job extra session_start fields, fallible attach status, detailed close error capture, and session state persistence. Added driver methods for job metadata, run state, recording attachment, host prompt updates and state saves.

`ai/src/session/state.rs`, `ai/src/session.rs`: added flat optional job provenance fields to `state.json` and `meta.json` (job_id, run_number, trigger, profile, cwd, origin_session_id, run_state, recording_error, incomplete), persisted deliberately with `incomplete: true` while running, and scrubbed registered provider secrets from state/meta JSON before writing.

`cli/src/daemon/jobs.rs`, `cli/src/daemon/jobs/agent.rs`, `cli/src/daemon/jobs/shell.rs`: each agent claim mints a per-run session ID and run number, persists a running run record, records usage from provider rounds, writes the report with `session_id`, marks recording failures/incomplete states without aborting the job, and accumulates job usage. Jobs now carry `origin_session_id`, `runs` (session_id/run_number/state/outcome/error/incomplete/recording_error/usage/report_file), cumulative `usage`, and latest recording status/error.

`cli/src/daemon/jobs/storage.rs`, `cli/src/daemon/jobs/command.rs`, `cli/src/daemon.rs`: snapshot schema v4 (reads v1-v4) validates and recovers run records; crash recovery marks job and session sidecars incomplete with interruption errors. Protocol v17 adds origin_session_id. `gev jobs` prints origin/latest session and run state, recording errors, and report paths.

`cli/src/daemon/jobs/agent.rs`: API/client env setup retained, keyed turns keep credential protections and state redaction, and report JSON now includes `session_id`.

`cli/tests/cli_pipes.rs`, `ai/src/session/state.rs`, `cli/src/daemon/jobs.rs`: tests for repeat/session links/meta/usage/reports/listing, recording failure, daemon crash recovery, key leakage, state redaction, and interrupted-run recovery.

No new dependencies; no docs were changed. Release `gev.exe` grew from 13,596,672 bytes at baseline HEAD `06fbb19` to 13,875,712 bytes (+279,040).

## How

Slice 8's daemon agent driver had been constructed with logging off and only wrote its report. The new path attaches the same CLI `Recording`/embedded logger and session state persistence used by recorded one-shot CLI asks, with the job identity installed before the start record and initial state/meta write. Events stream through the embedded logger while running; initial state/meta are written with `incomplete: true`, then finalized after recording close and report writing. Failure to create, attach, flush or write recording/state is captured into `recording_error` and leaves the run incomplete while the provider turn still completes. On daemon restart, recovery marks the running run and its session files incomplete instead of pretending completion.

The submitting session ID is sourced only from an attached logger, so CLI-added jobs and unrecorded asks carry no origin. Jobs retain all run records and cumulative usage; sessions are never pruned. Job usage uses the same token component names as logger usage totals (`input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost`).

Provider keys remain memory-only: the logger scrubs events/payloads, state/meta serialization now scrubs registered secrets from all string fields, report/answer redaction remains, and keyed shell protection remains active.

## Verification

All commands were Windows-native, quiet, and each named suite was run once at the final revision unless noted.

- `cargo check --manifest-path cli/Cargo.toml --all-targets` — passed.
- `cargo check --manifest-path ai/Cargo.toml --all-targets` — passed.
- `cargo check --manifest-path tui/Cargo.toml --all-targets` — passed.
- `cargo test --manifest-path ai/Cargo.toml --all-targets --locked --no-fail-fast --quiet` — exit 0. `gev-ai lib`: 785 passed, 0 failed; all integration targets passed, including 0 failures across `ai_native_wire`, `se1_shell_native`, and the shell suites; only the pre-existing ignored collector-perf probe was ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --locked --quiet` — 327 passed, 0 failed, 3 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes --locked --quiet` — 69 passed, 0 failed, including:
  - `scheduled_agent_repeat_records_linked_sessions_meta_usage_and_reports` (repeat, both-way links, meta fields, per-run/cumulative usage, report session IDs, listing, accumulating sessions),
  - `scheduled_agent_recording_failure_is_incomplete_but_job_completes`,
  - `scheduled_agent_crash_leaves_an_incomplete_session_and_recovers_the_job`,
  - `scheduled_agent_reads_a_stored_key_at_fire_and_honors_the_global_switch` (all session/config artifacts scanned for the canary),
  - existing scheduled-agent success/failure/admission tests.
- An earlier broad `cli --all-targets` run at a near-final revision gave `cli_ask` 43 pass, `cli_command` 11 pass, `cli_delegate` 26 pass, `cli_model` 6 pass, `cli_recovery` 1 pass, `cli_setup` 3 pass; `se3_embedded` was 81 pass / 1 fail (`interrupt_guard_restores_the_previous_handler`, console Ctrl+C restoration timeout). The same single test fails identically on stashed baseline `06fbb19` in this console environment, so it is pre-existing/outside this change. One transient parallel `gev` bin failure (`a8e_model_add_stored_provider_completes_and_answers`) passed alone and in the final full bin run.
- `cargo build --manifest-path cli/Cargo.toml --release --locked --bin gev` — release size 13,875,712 bytes (baseline 13,596,672 bytes).
- `git diff --check` — clean.

## Left over

No retention/pruning was added, per requirement; job run sessions accumulate. Full cross-platform CI was not dispatched or watched.

## Original prompt
