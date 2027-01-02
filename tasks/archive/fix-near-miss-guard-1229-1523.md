Agent: pi
Start time: 2026-12-29 15:23 +08:00
End time: 2026-12-29 15:33 +08:00

- Outcome: B6 near-miss subcommand guard implemented with Damerau distance-1 detection, length gate, `--` override limited to the guard, regression tests, and full verification; committed and pushed.

## Requirements checklist

- [x] B6. Single bare argument within Damerau edit distance 1 of subcommands open, new, session, model, profile, config, ext exits 2 with "did you mean gev <subcommand>?" and never auto-runs corrected command.
- [x] Skip arguments shorter than 4 characters (e.g. opn passes through).
- [x] `gev -- <word>` sends word as question and bypasses only the near-miss guard, nothing else.
- [x] Multi-word input unchanged (`gev what is config` still asks); `hey` passes through as question.
- [x] Tests: conifg, sesion, modle, porfile exit 2 naming intended subcommand; hey passes as question; gev -- conifg asks; multi-word unchanged; 3-char near-miss passes through.
- [x] Windows-native verification: full cargo test per affected package (ai, cli, tui) once with runner exit codes.
- [x] Flowork record in tasks/current/ moved to tasks/archive/ when done; push to feat/config-page-v2; do not consolidate.

## What changed

- `cli/src/document.rs`
  - Added `near_miss_subcommand`, matching a token of at least 4 characters against the exact subcommand list `open`, `new`, `session`, `model`, `profile`, `config`, `ext` using Damerau distance 1: one substitution, one insertion/deletion, or one adjacent transposition. Exact matches and shorter tokens return `None`.
- `cli/src/main.rs`
  - Imported the guard and applied it in `ai_route` to a single question token before the path-like guard, returning exit 2 with `gev: unknown subcommand '<word>' — did you mean gev <subcommand>?` and never invoking the corrected command.
  - Added `AskArgs::near_miss_bypass`; a leading `--` in the ask grammar marks the override and lets the word through to the question. It does not bypass the path-like guard, flag-in-question checks, or other validation.
  - Updated nearby grammar comments for the narrow `--` role.
- `cli/src/tests.rs`
  - Reworked the old delimiter test to pin `--` as near-miss override only (bare `--` still usage error; `-- main.rs` still path-like exit 2; `-- conifg` parses with bypass; `-- --log` still flag-in-question error).
  - Added Damerau/subcommand/length-gate unit test covering all examples and the in-process exit-2 guard.
- `cli/tests/cli_ask.rs`
  - Added binary-level tests: conifg, sesion, modle, porfile each exit 2 with intended suggestion and zero provider requests; `hey`, `opn`, `what is config`, and `-- conifg` each send their question and answer against the stub; `-- main.rs` still hits the path-like guard with zero requests.

## How

- Added the two integration tests first and ran them against unmodified code: `conifg` reached the stub as a question (exit 0), and `gev -- conifg` failed as unknown flag `--` (exit 2), reproducing the defect.
- Implemented the pure Damerau guard, wired the single-token check and `--` override, updated unit/integration coverage, then ran targeted tests and full package suites.

## Verification

Windows-native only; no WSL/Linux runs.

- Baseline red check before implementation: `cargo test --manifest-path cli/Cargo.toml --test cli_ask near_miss` failed both new tests (conifg asked with exit 0; `-- conifg` exited 2 unknown flag).
- Targeted after implementation:
  - `cargo test --manifest-path cli/Cargo.toml --bin gev the_delimiter_only_overrides_the_near_miss_guard` — exit 0 (1 passed).
  - `cargo test --manifest-path cli/Cargo.toml --bin gev near_miss_subcommands_use_damerau_distance_one_and_skip_short_tokens` — exit 0 (1 passed).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask near_miss` — exit 0 (2 passed).
- `cargo test --manifest-path ai/Cargo.toml` — runner exit 0. All targets passed: lib 781 passed; ai_client 13; ai_host_proof 5; ai_native_wire 21; ai_real_provider 2; ai_session 11; ai_stored 3; c1_downgrade_gate 1; context_segments 61; se1_collector_memory 1; se1_collector_perf 0 passed/1 ignored; se1_embedded_log 6; se1_shell_collector 8; se1_shell_collector_native 5; se1_shell_context_bound 6; se1_shell_custody 5; se1_shell_events 3; se1_shell_file_tracking 6; se1_shell_foundation 15; se1_shell_limits 9; se1_shell_logger_attachment 5; se1_shell_native 7; se1_shell_parallel 10; se1_shell_parallel_spool 4; se1_shell_raw_output 5; se1_shell_recording 2; se1_shell_turn_summary 2; se1_shell_windows 2; platform-gated se2a1_unix/probes/reclamation, se2a2_unix, se2a3_unix, se2h2_unix, se2h3a_macos_probes, se2h3b_linux/macos 0 passed; se2b3_windows 5; se3_a_admission 4; doc-tests 0.
- `cargo test --manifest-path cli/Cargo.toml` — runner exit 101. All targets passed except the known pre-existing `se3_embedded` failure: bin gev 305 passed/3 ignored; cli_ask 42; cli_command 11; cli_delegate 26; cli_model 6; cli_pipes 54; cli_recovery 1; cli_setup 3; se3_embedded 77 passed, 1 failed (`interrupt_guard_restores_the_previous_handler`, watchdog timeout waiting for Ctrl-C restoration). This same test fails identically on unmodified 0d48304 (established by stashed-worktree check in the previous task record), so it is environmental/pre-existing and unrelated to this change.
- `cargo test --manifest-path tui/Cargo.toml` — runner exit 0. All targets passed: lib 715 passed; bin gev_editor 7; ai_a7a 5; golden 2; highlight 9; state_cli 2; doc-tests 0.
- `git diff --check` passed.

## Left over

- Pre-existing Windows environment failure in `cli/tests/se3_embedded.rs::interrupt_guard_restores_the_previous_handler` remains; reproducible at baseline 0d48304.
- No CI dispatch/polling performed (dispatched separately per instruction).
- No docs updated beyond this task record.

## Original prompt


B6. Near-miss subcommand guard (Jojo)
A typo'd subcommand (gev conifg, gev sesion) currently falls through to
the implicit ask and costs a model round trip. Guard it, same shape as the
path-like guard:
A single bare argument within edit distance 1 of a subcommand (open,
  new, session, model, profile, config, ext), counting a swapped
  adjacent pair as one edit (Damerau), exits 2 with a "did you mean
  gev <subcommand>?" message. Never auto-run the corrected command.
Skip arguments shorter than 4 characters.
gev -- <word> sends the word as a question anyway. This reintroduces --
  solely as this guard's override (it was removed in A8); it bypasses only
  the near-miss guard, nothing else.
Multi-word input is unchanged: gev what is config still asks.
Test: conifg, sesion, modle, porfile each exit 2 naming the intended
subcommand; hey passes through as a question; gev -- conifg asks;
multi-word input unchanged; a 3-character near-miss (e.g. opn) passes
through. follow flowork
