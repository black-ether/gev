# feat: SE2-H1c embedded CLI migration and launch coverage

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21 21:21:23 +0800
- Completed: 2026-12-21 21:34:34 +0800

## Report

- Outcome: done for H1c at checkpoint; awaiting review, unmerged, H2 not begun. Starting revision was `51a39ef005e5b9882b4a2022bd47207c30bcdce4` (latest pushed H1b-R1 checkpoint, including the manual encoder branch corrections). Commits: `982d48a44191bfc0301f475376ddcc1b0467b3e0` (encoder correction regression coverage), `aa05b8c5ffa2e1f629c20c64ade133df94cd1e80` (caller migration), plus this closing detector/archive commit.
- What changed:
  - Encoder tests: verified the already-applied corrections in `ai/src/exec/windows/transport/encoding.rs` and `ai/src/exec/windows/tests/support.rs`; added zero/one/multiple-backslash-before-quote cases, defective cases in the launcher/transport differential, a `CommandLineToArgvW` native-parsing round-trip test, and a production Git Bash/PowerShell shape test to `ai/src/exec/windows/transport/tests.rs`. No broader transport changes.
  - Callers: migrated `cli/src/extensions.rs` Windows `spawn` to `gev_ai::launch` with the final replacement environment (inherited parent env when granted, otherwise cleared, always overriding `GEV_EXTENSION_DATA_DIR` case-insensitively), inherited stdio, inherited cwd and `Console::Parent`; Unix `posix_spawn` unchanged. Migrated `cli/src/document.rs` Windows rrg launch (via `run_rrg_process`) to `gev_ai::launch` with lexically absolute selected path, exact args, inherited environment/cwd, null stdin, separate piped stdout/stderr drained concurrently by `wait_with_output`, `Console::Parent`, and existing failure classification; non-Windows `Command` unchanged. Added/extended Windows compatibility fixtures and tests in `cli/tests/cli_delegate.rs` and `cli/tests/cli_pipes.rs`.
  - Launch coverage: added `scripts/check-windows-launchers.py` with a reviewed allowlist (categories: restricted launcher, accepted native executor, restricted-launcher caller, deferred site, production-non-windows, test-only) and positive-control verification.
- How: inspected accepted launcher/transport/prompt context; preserved selected executable identity without re-resolution; built extension env from `std::env::vars_os()` with managed data-dir replacement; reused H1b restricted launcher/fixtures; audited first-party launch forms and resolved Windows dependency closures; implemented narrow textual tripwire with stale-entry checking and explicit process/reachability/host-gate metadata.
- Launch-site inventory and reachability decisions:
  - `ai/src/launch/windows/native.rs` `CreateProcessW`: accepted restricted launcher; allowlisted `restricted-launcher`.
  - `ai/src/exec/windows/supervision.rs` `CreateProcessW`: accepted Windows shell executor native acquisition; allowlisted `accepted-native-executor`.
  - `cli/src/extensions.rs` Windows `spawn` -> `gev_ai::launch`: embedded `gev` CLI process; migrated; allowlisted `restricted-launcher-caller`.
  - `cli/src/document.rs` Windows `run_rrg_process` -> `gev_ai::launch`: embedded `gev` CLI process on the ask route before a turn; migrated; allowlisted `restricted-launcher-caller`.
  - `cli/src/daemon.rs` `daemon_start` `std::process::Command::new(exe)`: deferred; only reached by `run_invocation -> daemon::daemon_command -> daemon_start` (`gev daemon start`/`restart`), which never constructs a `Session`/`Driver` and returns before any turn. The daemon server process (`gev --serve-ai`) runs `daemon::serve` through a different main route and never calls `daemon_start`; the launch target is a separate detached child. Host gate: before enabling an executor in any process that can reach daemon startup (e.g. unified/in-process daemon lifecycle), migrate this site or keep it outside executor-hosting processes; detached/file stdio is outside the current launcher interface.
  - `tui/src/repo.rs` `run_git_program` `Command::new(program)`: deferred; production Windows site in the separate `gev-editor` process/binary, not reachable in the embedded `gev` CLI executor-hosting process. Host gate: editor host enablement; migrate to restricted launcher or keep editor host disabled.
  - Production non-Windows paths unchanged and classified `production-non-windows`: `cli/src/extensions.rs` Unix `libc::posix_spawn`; `cli/src/document.rs` `#[cfg(not(windows))] Command::new(rrg)`; `cli/src/daemon.rs` macOS `Command::new("/bin/ps")`; `ai/src/exec/unix.rs` `libc::fork` and `libc::execve` (Unix executor). H3 owns Unix safety.
  - Test-only: inline `#[cfg(test)]` sites in `ai/src/aistate.rs`, `ai/src/gevcard.rs` (2), `ai/src/gevcard/keyring.rs`, `ai/src/persist.rs`, `ai/src/profile.rs`, `ai/src/launch/windows.rs` (2), `cli/src/update/seal.rs`, `cli/src/update/transaction/images.rs`, `cli/src/update/transaction/sweep.rs`, `tui/src/repo.rs` (2), `tui/src/state.rs` are allowlisted `test-only`; 19 more path-based test-source findings are auto-classified test-only.
  - Dependency launch-surface audit (point in time, not proof): Windows host resolved closures for `gev-ai`, `gev-cli`, `gev-editor` were inspected. `keyring`, `keyring-core`, `windows-native-keyring-store`, `ureq`, `reqwest`, used `tokio` surface and `tempfile` contain no runtime process-spawn call in the used Windows surface; `crossterm` `tput` spawn is `cfg(unix)` only; `libc`/`windows-sys`/`winapi` provide declarations only; `crc32fast`/`httparse` build scripts invoke `RUSTC` at build time, not host runtime; `secret-service`/`async-process` are absent from Windows host target closure. New/unmanaged dependency spawns remain a host-enablement gate (D9).
- Detector positive control: normal run `python3 scripts/check-windows-launchers.py` -> `reviewed=25 findings=44 path-test-only=19 categories=[accepted-native-executor=1, deferred-site=2, production-non-windows=5, restricted-launcher=1, restricted-launcher-caller=2, test-only=33]`, exit 0. Temporarily appending an unreviewed production `std::process::Command::new("unreviewed-tool")` to `cli/src/extensions.rs` made the detector exit 1 and report `cli/src/extensions.rs:777 [command-new] let _ = std::process::Command::new("unreviewed-tool");`; file restored and clean rerun passed.
- Verification (native Windows host):
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests -- --test-threads=1`: 15 passed, 0 failed (includes 3 new encoder tests and updated differential).
  - `cargo test --manifest-path ai/Cargo.toml --lib launch::windows -- --test-threads=1`: 22 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev rrg -- --test-threads=1`: 6 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_delegate` selected exact tests: `extension_dispatch_ignores_decoys_preserves_managed_env_and_does_not_inherit_handles`, `extension_preserves_arguments_stdio_cwd_data_and_status`, `extension_install_copies_declared_files_and_requires_an_explicit_grant`, `registered_editor_wins_over_sibling_and_path`, `editor_bindings_keep_a_restricted_installation_restricted`, `exit_codes_propagate_exactly`: 6 passed, 0 failed.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes` selected exact tests: `rrg_outline_captures_drains_stderr_and_preserves_cwd_and_selection`, `rrg_outline_does_not_inherit_parent_inheritable_handles`, `file_context_serves_outline_and_need_from_the_snapshot`, `rrg_absent_degrades_with_the_not_found_note`, `rrg_execution_failure_degrades_with_its_own_note`, `rrg_malformed_output_degrades_with_its_own_note`: 6 passed, 0 failed.
  - `cargo check --manifest-path ai/Cargo.toml` and `cargo check --manifest-path cli/Cargo.toml`: passed (two pre-existing unused-import warnings in `ai/src/exec/windows.rs`).
  - `rustfmt --edition 2021 --check --config skip_children=true ai/src/exec/windows/transport/tests.rs`: clean; `python3 -m py_compile scripts/check-windows-launchers.py`: clean; `python3 scripts/check-windows-launchers.py`: clean; `git diff --check`: clean.
  - Formatting note: `rustfmt --check` on the modified pre-existing `cli/src/*.rs` and `cli/tests/*.rs` fails on baseline formatting in those files; they were not mass-reformatted (to avoid unrelated diffs).
- Left over / remaining blockers: H2 console policy and probe/manual observations remain undone; H4 resource limits and SE3 host attachment remain undone; deferred daemon/editor sites remain behind their host gates; dependency audit is point-in-time and not proof; no full CI (per boundary); non-Windows branches were left textually unchanged and not compiled natively on Unix here.
- Time: Started 2026-12-21 21:21:23 +0800; Completed 2026-12-21 21:34:34 +0800 (13m11s wall including compilation and native test runs; active implementation excluding builds/tests about 8–9 minutes).

## Requirements checklist

- [x] Verify and report exact starting revision before implementation.
- [x] Encoder correction regression coverage for zero, one and multiple backslashes before embedded quotes.
- [x] Include defective case in launcher/transport differential test.
- [x] Verify round-trip against independent native parsing reference.
- [x] Confirm Git Bash and PowerShell production command-line shapes unchanged.
- [x] Run targeted transport tests and commit encoder correction separately.
- [x] Migrate extension dispatch in `cli/src/extensions.rs` to restricted launcher.
- [x] Migrate rrg outline generation in `cli/src/document.rs` to restricted launcher.
- [x] Preserve executable selection, path, argv, environment, cwd, stdio, concurrent draining and failure classification.
- [x] Complete reachability audit of known production launch sites and dependency surfaces.
- [x] Implement narrow launch-site detector and reviewed allowlist with deferred gates.
- [x] Demonstrate detector detects intentionally introduced unreviewed launch site.
- [x] Run targeted native Windows compatibility tests for both migrated callers.
- [x] Run affected compilation, formatting and Git whitespace checks.
- [x] Archive task record, commit and push checkpoint branch; stop at H1c awaiting review.

## Plan

1. Verify starting revision and read H1c context.
2. Add encoder regression cases and run targeted transport tests; commit correction separately.
3. Migrate extension dispatch and rrg outline callers to restricted launcher with compatibility tests.
4. Audit reachability and process boundaries for production launch sites.
5. Add `scripts/check-windows-launchers.py` detector, allowlist and positive control.
6. Run targeted native verification, compilation/format/whitespace checks, archive, commit and push.

## Original prompt

> # SE2-H1c — Embedded CLI Migration and Launch Coverage
>
> Repository: `C:\Users\ncode\scripts\gev`
>
> Branch: `feat/se2-host-safety`
>
> Starting revision: latest committed and pushed SE2-H1b-R1 checkpoint.
>
> Verify and report the exact starting SHA before implementation.
>
> H1a, H1b and H1b-R1 are accepted at the checkpoint level.
>
> ## Required context
>
> Read:
>
> - Repository workflow instructions.
> - `MAP.md`.
> - Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md`.
> "C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
> - `tasks/archive/feat-se2-h1a-launcher-1221-2017.md`.
> - `tasks/archive/feat-se2-h1b-launcher-1221-2033.md`, including the R1 addendum.
> - H1b-R1 task record.
> - Existing launcher implementation and immediate CLI consumers.
>
> ## Preliminary checkpoint — Encoder correction
>
> Authorize only the confirmed quoting correction identified by H1b-R1.
>
> 1. Correct the backslash-before-embedded-quote branch in `ai/src/exec/windows/transport/encoding.rs`.
> 2. Correct the equivalent test-only helper in `ai/src/exec/windows/tests/support.rs`.
> (step1 and 2 already corrected by me manually, you could check)
> 3. Add regression cases covering zero, one and multiple backslashes before embedded quotes.
> 4. Include the defective case in the launcher/transport differential test.
> 5. Verify round-trip behavior against an independent native parsing reference.
> 6. Confirm existing Git Bash and PowerShell production command-line shapes remain unchanged.
>
> Run targeted transport tests.
>
> Commit this correction separately before beginning caller migration.
>
> No broader transport changes or refactoring.
>
> ## H1c.1 — Migrate immediate Windows callers
>
> Migrate:
>
> - Extension dispatch in `cli/src/extensions.rs`.
> - rrg outline generation in `cli/src/document.rs`.
>
> Use the accepted restricted Windows launcher.
>
> Preserve:
>
> - Existing executable selection and path semantics.
> - Exact argument boundaries.
> - Environment inheritance and replacement behavior.
> - Working directory.
> - Extension data-directory environment handling.
> - Extension inherited stdin/stdout/stderr.
> - rrg null stdin and separately captured stdout/stderr.
> - Concurrent output draining.
> - Exit-code propagation and existing failure classification.
>
> Do not change non-Windows behavior.
>
> Keep existing production console behavior. H2 owns the console policy decision.
>
> ## H1c.2 — Reachability audit
>
> Audit all known production process-launch sites and dependency launch surfaces.
>
> Determine whether each launch site is reachable within a process that will host the embedded shell executor.
>
> Include:
>
> - Extension dispatch.
> - rrg outline generation.
> - Daemon startup.
> - Editor Git worker.
> - Other discovered native or standard-library launch paths.
>
> Record concrete reachability evidence and process boundaries.
>
> A deferred site must have an explicit reason and future host-enablement gate.
>
> Do not defer a reachable unrestricted launcher merely because it belongs to another module or feature.
>
> If an unexpected reachable path requires a substantial interface expansion or changes another host's behavior, stop and report.
>
> ## H1c.3 — Launch-site regression detector
>
> Implement the narrow detector and reviewed allowlist required by the accepted plan.
>
> Requirements:
>
> - Identify new unreviewed first-party Windows launch sites.
> - Distinguish production, test-only, accepted native executor and restricted launcher paths.
> - Record deferred sites with their reachability justification and host gate.
> - Demonstrate that an intentionally introduced unreviewed launch site is detected.
>
> The detector is a regression tripwire, not proof of complete inheritance safety.
>
> Do not build a general static-analysis framework.
>
> ## Verification
>
> Run targeted native Windows compatibility tests for both migrated callers.
>
> Cover:
>
> - Executable-selection decoys.
> - Argument preservation.
> - Environment inheritance and clearing.
> - Working directory.
> - Extension stdio and exit status.
> - rrg stdout/stderr capture and failure behavior.
> - Restricted inheritance through the actual migrated caller paths.
> - Existing affected launcher and transport regression tests.
>
> Reuse H1b fixtures where appropriate. Do not repeat unrelated full suites.
>
> Run affected compilation checks, formatting and Git whitespace checks.
>
> ## Boundaries
>
> - No H2 production console flag changes.
> - No Unix launcher changes.
> - No editor or daemon attachment.
> - No speculative launcher expansion.
> - No custody or supervision redesign.
> - No new dependencies.
> - No full CI.
> - No merge into shell-execution.
>
> ## Workflow
>
> Initial active-run budget: 15–25 minutes, excluding compilation and native verification.
>
> Keep the encoder correction, caller migration and launch-coverage work as distinguishable commits on the same integration lineage.
>
> Stop at a coherent checkpoint if an architectural issue emerges.
>
> ## Closeout
>
> Create and archive the task record according to repository workflow requirements.
>
> Report:
>
> - Exact starting and resulting revisions.
> - Encoder correction and regression evidence.
> - Migrated caller behavior.
> - Complete launch-site inventory and reachability decisions.
> - Deferred sites and their host gates.
> - Detector positive-control evidence.
> - Exact test commands and results.
> - Remaining blockers.
> - Implementation and verification time.
>
> Commit and push the checkpoint branch.
>
> Stop at H1c awaiting review. Do not begin H2.
