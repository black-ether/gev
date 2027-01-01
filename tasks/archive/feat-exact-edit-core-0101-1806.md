Agent: Codex
Start time: 2027-01-01T18:06:08.0199240+08:00
End time: 2027-01-01T18:29:30.9755785+08:00

- Outcome: A1 implemented and verified on Windows x64 and Debian WSL x64. All 12 failures in the broader Windows run reproduced on the source baseline.

## Requirements checklist

- [x] Validate 1–32 exact replacements against one UTF-8 snapshot and preserve untouched bytes and line endings.
- [x] Commit through guarded same-directory replacement, with platform-specific refusals and owned staging cleanup.
- [x] Provide bounded diagnostics naming all failing indices and actionable closest-block evidence.
- [x] Verify the focused byte, validation, diagnostics, path, and replacement fixtures and compare release binary sizes.

## What changed

- Added the private `gev-ai` exact-edit core. It strictly decodes one path and 1–32 replacement pairs and returns the exact bytes before and after a successful edit for later recording.
- Added focused fixtures for encoding, endings, overlap, ambiguity, size, diagnostics, paths, file identity, permissions, staging failure and Windows open-target refusal.

## How

- Checks all exact matches against one UTF-8 snapshot. It uses raw byte offsets for splicing, treats a leading BOM as metadata and assigns replacement line endings by ordinal.
- Uses an exclusive same-directory staging file, copies mode and closes the stage. It retains the original file identity while rechecking the requested path and streaming the original bytes, then closes its original handle before the single rename attempt. Windows probes for share-delete conflicts when rename returns access denied.
- Caps the entire refusal at 4 KiB. Diagnostic-only candidate discovery has work and excerpt limits and names every failing edit index. It supplies a complete copyable block or a targeted reread instruction.

## Verification

- Core revision `433af30`. `cargo test --locked --manifest-path ai/Cargo.toml --lib edit::tests -- --nocapture` passed on Windows x64 (14) and on Debian WSL x64 (15, native ext4 checkout). Windows exercised an actual conflicting open handle and a symlink. Linux exercised target mode, actual access denial and symlink retargeting.
- Windows x64 broader `gev-ai` run at `1b8b3c3`, with `--all-targets --no-fail-fast`.
  - Failed targets were `lib` (799 passed, 5 failed), `ai_native_wire` (23 passed, 2 failed) and `se1_embedded_log` (1 passed, 5 failed). All 12 individual recorder failures reproduced at `6ba0400` using the same scratch root. Baseline filters were `ailog::embedded` for `lib`, `recorder_` for `ai_native_wire` and the entire `se1_embedded_log` target. The failures were permission refusals or missing recording output.
  - Passing targets included `ai_client` (13), `ai_host_proof` (5), `ai_real_provider` (2), `ai_session` (12), `ai_stored` (3), `c1_downgrade_gate` (1), `context_segments` (61), and `se1_collector_memory` (1).
  - Passing shell targets included `se1_shell_collector` (8), `se1_shell_collector_native` (5), `se1_shell_context_bound` (6), `se1_shell_custody` (5), `se1_shell_events` (3), `se1_shell_file_tracking` (6), `se1_shell_foundation` (15), `se1_shell_limits` (9), `se1_shell_logger_attachment` (5), `se1_shell_native` (10), `se1_shell_parallel` (10), `se1_shell_parallel_spool` (4), `se1_shell_raw_output` (5), `se1_shell_recording` (2), `se1_shell_turn_summary` (2) and `se1_shell_windows` (2). `se2b3_windows` (5) and `se3_a_admission` (4) also passed.
  - `se1_collector_perf` had one ignored test. `se2a1_unix`, `se2a1_unix_probes`, `se2a1_unix_reclamation`, `se2a2_unix`, `se2a3_unix`, `se2h2_unix`, `se2h3a_macos_probes`, `se2h3b_linux` and `se2h3b_macos` had zero runnable cases on Windows.
- Windows `gev-ai` doctest command completed with zero doctests. `rustfmt --check` for the new module and `git diff --check` for the code passed.
- Windows x64, Rust 1.100.0, `cargo build --locked --release --manifest-path cli/Cargo.toml`. `gev.exe` measured 13,904,384 bytes at `6ba0400` and 13,903,360 bytes at `433af30`, a decrease of 1,024 bytes.
- Removed the task-owned scratch and verification worktrees. The closing commit leaves `feat/edit-exact-core` clean. The branch is local.
- The start timestamp was captured after the initial reference read.

## Left over

- The final recheck and rename leave a race with concurrent writers, as specified by the design.
- macOS and milestone CI remain unverified. CLI integration and recording belong to later work.

## Original prompt
Follow Flowork
## Source findings (feat/agent-cli-usability 6ba0400)

- Shell on by default when profile omits capabilities.shell; -a redundant, --no-shell existing opt-out; CLI defaults embedded. Leave shell/backend selection intact. Plain embedded ask gets edit by default; --no-shell and profile shell-off can still edit; edit_tool=false is independent opt-out.
- Scheduled agents share HostPromptKind::Cli + embedded driver; editor is Protocol; plain and shell-aware embedded CLI paths construct separately. Opt in explicitly at ordinary embedded CLI ask + local continuation only; shared Session default off; host permission + resolved profile switch both required. Command generation unchanged.
- Opt-in shell-from-prose branch + native nudge exist. Enforce native-only on supported CLI path even if textual_tool_calls="execute"; profiles stay readable; never translate prose into executable call.
- Fresh CLI recording uses embedded writer; local resume sync writer with sidecars; recording policy independent of shell route. One diff sidecar contract, 1 MiB ceiling both paths; preserve logging policy; keep attached writer on resume.

Risks concentrate: same-batch shell custody, Windows replacement/open-target refusal, strict provider request/replay, recording loss, source-proof revalidation. Git summaries can miss equal-numstat/equal-line-count changes — observer at shell segment boundaries, limitation described accurately.

### A1. Exact replacement, guarded write and diagnostics

- **Objective and scope.** Implement one existing-file edit with 1–32 exact
  replacements, all-or-none validation, byte-preserving output, and
  actionable bounded refusals.
- **Dependencies.** The byte, path and failure contract in design §§1–5.
  The core can be developed independently of its CLI entry points.
- **Existing code and changes.** Add a private edit implementation in
  `gev-ai`. Reuse permission and exclusive-file creation conventions in
  `ai/src/temp.rs`, replacement patterns in `session/state.rs`, and the
  existing digest code where needed. Keep one UTF-8 snapshot, normalized
  comparisons with raw offsets, and a byte-splice result usable by the
  recorder. Check every pair against the same snapshot, count overlapping
  occurrences, reject ambiguity, overlap, empty `old` and normalized no-op,
  then apply in file order. Preserve untouched bytes and BOM, assign new
  endings by ordinal, use the file's dominant ending with LF on ties, and
  keep lone CR as content. Resolve symlinks to the target and refuse invalid
  or read-only targets before staging. Use same-directory exclusive staging,
  copy mode, close before rename, and recheck target binding and original
  bytes before replacement or retries. A streaming recheck avoids a second
  file-sized allocation. File IO stays synchronous and there is no
  edit-specific file-size cap.
- **Diagnostics.** Keep matching and diagnostic candidate discovery distinct.
  Name all failing indices in a UTF-8-safe 4 KiB result and use remaining
  budget for the first detailed miss. Cap candidates, scoring and excerpt
  bytes. Handle partial-line candidates and whitespace, case and punctuation
  differences in the diagnostic pass. Label escaped, truncated and
  budget-exhausted evidence accurately. Give a copyable block when complete
  and a targeted reread instruction when it is insufficient. Distinguish
  locked, denied, missing, stale and invalid UTF-8 targets in the text.
- **Acceptance and focused verification.** Use table fixtures for BOM,
  CRLF/LF/mixed/ties, stray CR, Unicode, partial lines and EOF. Cover overlaps,
  adjacent edits, deletion, ambiguous counts, all-invalid batches, big files
  and result cap under a huge line. Use deterministic pre-rename modification
  and write-failure fixtures. Check link targets, permissions, Windows path
  forms and open-target refusal, stage cleanup, and unchanged original bytes
  on validation and supported replacement failures.
- **Complexity and recommended agent.** Large. Rust filesystem and
  text-processing specialist with Windows and Unix experience.
  
  "C:\Users\ncode\scripts\gev-docs\GEV-EDIT-TOOL-DESIGN.md" lines 1–341 (§§1–5). Skip §6 range ops and §7 recording, later milestones.
  "C:\Users\ncode\scripts\gev-docs\gev repo context overview.txt"