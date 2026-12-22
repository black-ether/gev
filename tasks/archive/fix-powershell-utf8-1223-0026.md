# fix-powershell-utf8

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-23 00:26:51 +0800
- Completed: 2026-12-23 00:36:44 +0800
- Worktree: `C:\Users\ncode\scripts\gev-se2h-powershell-utf8`
- Branch: `fix/se2h-powershell-utf8` from `3c143e2`

## Report

- Outcome: done. Correction committed and pushed unmerged on `fix/se2h-powershell-utf8`, based on `3c143e2`; parent working tree in `C:\Users\ncode\scripts\gev` was left untouched.
- Root cause: PowerShell 7 inherits the console output code page (observed as `OutputEncoding` and `InputEncoding` = legacy code page, e.g. 437/1252) and initializes `[Console]::Out`/`[Console]::Error` with it. The transport encoded the user command as UTF-16LE Base64, so non-ASCII command text arrived intact, but `[Console]::Out.Write`/`[Console]::Error.Write` encoded output through the inherited legacy code page. Collector lossy UTF-8 decoding then produced `?? h?llo` with replacement characters.
- What changed:
  - `ai/src/exec/windows/transport/encoding.rs`: prepend one statement, `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)`, followed by a newline before user source in the encoded PowerShell command (`POWERSHELL_UTF8_OUTPUT_PREAMBLE`, `powershell_command_source`). No separate wrapper process, script file, options or console-policy changes.
  - `ai/src/exec/windows/transport.rs`: transport documentation updated and test-only exports added.
  - `ai/src/exec/windows/transport/tests.rs`: added unit coverage pinning the preamble/source composition and updated command-line shape expectations for the wrapper overhead.
  - `ai/src/exec/windows/tests/transport.rs`: updated transport spec expectation for the wrapper bytes and added `native_powershell7_transport_utf8_output_under_legacy_console_code_page`, which executes the exact prepared transport command line under legacy parent consoles 437 and 1252 and asserts exact UTF-8 bytes separately for stdout and stderr (including `世界` and `é`).
- Encoding determination from evidence:
  - Only `[Console]::OutputEncoding` is set. It controls both `[Console]::Out` and `[Console]::Error`, and PowerShell output pipeline writes; setting it to BOM-free UTF-8 fixed both streams in the legacy-code-page test.
  - `[Console]::InputEncoding` is not set: it decodes console input only; production stdin is NUL and unrelated to captured stdout/stderr.
  - `$OutputEncoding` is not set: under both code pages PowerShell 7 reported it already as `utf-8`, and it governs input encoding to native commands rather than console writes.
- Reproduction evidence:
  - Local system default is UTF-8 (`Default.CodePage=65001`), so hidden private consoles did not fail by default; reproduction forced the legacy console with `chcp 437`/`chcp 1252` before launching pwsh.
  - Direct probe command: `cmd` ran `chcp 437` (or `1252`), then `pwsh -NoLogo -NoProfile -NonInteractive -Command` writing `世界 héllo` via `[Console]::Out.Write` and `[Console]::Error.Write`.
  - Observed encodings: CP437 `OutputEncoding=Codepage - 437`, `InputEncoding=Codepage - 437`, `$OutputEncoding=utf-8`; CP1252 analogous.
  - Observed raw bytes for `世界 héllo`: CP437 stdout/stderr `3f 3f 20 68 82 6c 6c 6f` (`?? h\x82llo`); CP1252 stdout/stderr `3f 3f 20 68 e9 6c 6c 6f` (`?? h\xe9llo`).
  - Before-fix deterministic test under legacy consoles failed on CP437 with observed lossy stdout `?? stdout �` vs expected `世界 stdout é` (same corruption class as CI `?? h�llo`). After fix it passes for both CP437 and CP1252 with exact bytes for stdout and stderr.
- Files changed (exact):
  - `ai/src/exec/windows/transport/encoding.rs`
  - `ai/src/exec/windows/transport.rs`
  - `ai/src/exec/windows/transport/tests.rs`
  - `ai/src/exec/windows/tests/transport.rs`
- Verification commands and results:
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::transport::native_powershell7_transport_utf8_output_under_legacy_console_code_page -- --exact --nocapture`: before fix failed (0 passed, 1 failed); after fix 1 passed, 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests`: 16 passed, 0 failed.
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::transport:: -- --test-threads=1`: 17 passed, 0 failed (includes original `native_powershell7_fidelity_unicode_multiline_and_utf8_output`, exit codes/high-bit preservation, timeout/cleanup, near-limit acceptance and over-limit pre-spawn refusal).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests:: -- --test-threads=1`: 145 passed, 0 failed.
  - `cargo check --manifest-path ai/Cargo.toml --lib`: passed.
  - `git diff --check`: passed.
  - Note: one initial parallel run of all Windows tests had two unrelated process-global test-seam race failures; each passed individually and the complete serialized Windows group passed 145/145.
- Left over / remaining verification:
  - Full CI was not dispatched per instruction. This corrected revision is ready to become the SE3-A baseline only after full CI passes at the exact candidate head.
  - No SE3-A implementation, host enablement, or custody/Job Object/console-policy/descriptor/resource-limit changes were made.
  - Parent worktree `C:\Users\ncode\scripts\gev` remains on `feat/se2-host-safety` at `3c143e2` with its pre-existing `MAP.md` modification and untracked `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md` preserved.

## Original prompt (verbatim)

Task: Fix PowerShell 7 UTF-8 output under a legacy Windows console code page.

Follow Flowork.

Baseline:
Local feat/se2-host-safety at 3c143e2

Create an isolated corrective branch or worktree from that revision, for example:
fix/se2h-powershell-utf8

Preserve the existing working-tree state in C:\Users\ncode\scripts\gev. In particular, do not modify, stage, move, or discard:
- MAP.md policy-amendment changes
- docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md
- docs/SE3-A-IMPLEMENTATION-PLAN.md

Problem:
Full CI run 51083506803 failed the Windows job twice in:
exec::windows::tests::transport::native_powershell7_fidelity_unicode_multiline_and_utf8_output

Expected output contains:
世界 héllo

CI observed corrupted output equivalent to:
?? h�llo

The command already reaches PowerShell through UTF-16LE Base64 -EncodedCommand. The likely defect is that gev does not establish UTF-8 for PowerShell console output, so [Console]::Out inherits the runner's legacy console code page.

Required work:
1. Reproduce the failure locally under a legacy console code page, such as 437 or 1252. Record the exact reproduction method and observed bytes or text.
2. Inspect the PowerShell transport in ai/src/exec/windows/transport/encoding.rs and the related tests.
3. Implement the smallest transport correction that makes captured PowerShell stdout and stderr reliably UTF-8 regardless of the inherited console code page.
4. Determine from evidence whether [Console]::OutputEncoding, [Console]::InputEncoding, and $OutputEncoding each need to be set. Do not set values without a demonstrated need.
5. Preserve existing command semantics, including:
   - exit codes
   - stdout and stderr separation
   - multiline commands
   - quoting and variable behavior
   - error reporting
   - timeout and cancellation behavior
   - command-line length accounting, including any wrapper overhead
   - refusal before process creation when the encoded command exceeds the Windows limit
6. Add or strengthen deterministic tests proving Unicode output survives when the parent console uses a legacy code page. Cover stderr as well as stdout if the correction affects both.
7. Run the targeted failing test, the relevant Windows transport tests, and the broader gev-ai Windows test group that is practical locally.
8. Archive the Flowork task record with the root cause, exact changed files, reproduction evidence, test commands, results, and remaining verification requirements.

## Constraints

- No SE3-A implementation.
- No host enablement.
- No unrelated refactoring.
- No changes to accepted custody, Job Object, console-policy, descriptor, or resource-limit mechanisms.
- Do not weaken the Unicode test or make it conditional on the runner code page.
- Do not dispatch full CI yet. Report the corrected revision first so full CI can run once at the exact candidate revision.

## Deliverable

Commit and push the corrective branch unmerged. Report the branch, exact head revision, root cause, files changed, local test evidence, and whether the corrected revision is ready to become the SE3-A baseline after full CI passes.

## Requirements checklist

- [x] Reproduce legacy-code-page failure with exact method and bytes/text
- [x] Inspect transport encoding and related tests
- [x] Smallest transport correction for captured PowerShell stdout/stderr UTF-8
- [x] Evidence-based determination on OutputEncoding / InputEncoding / $OutputEncoding
- [x] Preserve all command semantics and limit/refusal accounting
- [x] Deterministic tests for legacy parent code page, stdout and stderr
- [x] Run targeted, Windows transport, and practical broader Windows tests
- [x] Archive task record with root cause, files, repro, tests, remaining verification
- [x] Commit and push branch unmerged; report exact head and readiness
