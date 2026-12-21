# SE2b.2-C1 — Transport Corrections

- Agent: Pi
- Started: 2026-12-21 11:12 +0800
- Completed: 2026-12-21 11:15 +0800
- Branch: `feat/se2b2-windows-shell-transport`
- Implementation evaluated: `7daa8cc59edc340b7dda030f4f8f00eafac00b35`
- Archive revision: `48c0cdf`
- Evaluation: `C:\Users\ncode\Downloads\SE2B2-E1-EVALUATION-HANA.md`

## Report

- Outcome: done — B1, B2 and the narrow quoting correction are implemented, verified and recorded on `feat/se2b2-windows-shell-transport`, corrective implementation revision `52fd4ed3b41e15f8bdc462d9ac012f48f91a1914`; archived implementation record completed before pushing; left unmerged for Hana's C1 evaluation.
- What changed:
  - **B1 — Git Bash runner:** `GIT_BASH_RUNNER` now is `__gev_internal_command=$GEV_INTERNAL_SHELL_COMMAND; unset GEV_INTERNAL_SHELL_COMMAND; eval -- "$__gev_internal_command"`. `eval` is the final statement with no post-evaluation status handling, so user source cannot shadow the runner's status path; private-variable removal still precedes user source.
  - Added failing native regression first: `native_git_bash_runner_matches_direct_bash_semantics` in `ai/src/exec/windows/tests/transport.rs` failed pre-fix on `exit() { echo shadowed; }; false` with `Exited(0)`/`shadowed\n` versus direct Bash `Exited(1)`/empty. It now compares transport outcome and output to direct `bash --noprofile --norc -c` for nine cases: exit-function shadowing, ordinary success/failure, explicit `exit 7`, `exec` replacement, EXIT traps preserving and overriding status, `set -e`, and multiline commands.
  - **Quoting correction:** `push_windows_quoted_arg` doubles trailing backslashes before the closing quote. Deterministic unit test `command_line_quoting_handles_spaces_quotes_and_trailing_backslashes` covers quoted arguments with one/two trailing backslashes and a trailing backslash after an escaped quote; unquoted arguments unchanged.
  - **B2 — Archived record:** completed `tasks/archive/feat-windows-shell-transport-1221-1033.md` preserving original `7daa8cc` report/decisions/checklist/commands/test counts/limitations as historical evidence, marking missing original host/shell details as not reconstructed, and adding a separate C1 verification section with corrective revision, test evidence, measured host/shell details and preserved deferred findings.
- How: Narrow edits in `ai/src/exec/windows/transport.rs` and its tests; no shared code, supervisor, custody, reader, resolver or environment-policy changes. Archived record updated before push.
- Verification:
  - Pre-fix native regression failed with transport `Exited(0)` / `"shadowed\n"` versus direct Bash `Exited(1)` / empty output.
  - `cargo test --manifest-path ai/Cargo.toml --lib transport --offline -- --test-threads=1`: 24 passed, 0 failed (14 integration + 10 unit).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows --offline -- --test-threads=1`: 144 passed, 0 failed, 36.43s.
  - `cargo test --manifest-path ai/Cargo.toml --lib --offline -- --test-threads=1`: 562 passed, 0 failed, 57.35s.
  - `rustfmt --edition 2021 --check` on both changed Rust files and `git diff --check`: clean.
  - Host/shell: Windows 11 Home `10.0.26300.10251` x86_64-pc-windows-msvc, rustc/cargo `1.100.0`, Git Bash `GNU bash 5.2.12(1)-release (x86_64-pc-windows-msys)`, PowerShell `7.6.11`, git `2.39.0.windows.1`. No shared-code Unix regressions required.
- Left over: Hana's deferred findings preserved unchanged (no resolver/policy/supervisor/custody/reader redesign, no SE2b.3 integration, no full CI dispatch or stability campaign). Independent C1 evaluation remains.

## Requirements checklist

- [x] B1: Add a failing native regression for `exit() { echo shadowed; }; false` before changing the runner; make `eval` the final runner statement with no post-evaluation status handling; preserve private-variable removal before user source; verify direct Bash equivalence for exit-function shadowing, ordinary success/failure, explicit exit, exec, EXIT traps, `set -e` and multiline commands.
- [x] B2: Complete the archived implementation record with the actual original implementation report, decisions, checklist, commands, test counts, host/shell details and limitations, preserving the distinction between original implementation evidence and C1 verification without inventing evidence.
- [x] Additional narrow correction: fix the Windows argument quoting helper's trailing-backslash handling and add deterministic regression coverage.
- [x] Run focused transport tests, affected Windows execution tests and AI library tests; run shared-code Unix regressions only if shared code changes.
- [x] Complete archived record before pushing; commit and push unmerged; report exact revision and verification evidence; stop for Hana's C1 evaluation.

## Original prompt

```text
# SE2b.2-C1 — Transport Corrections

Branch: `feat/se2b2-windows-shell-transport`

Implementation: `7daa8cc59edc340b7dda030f4f8f00eafac00b35`

Archive revision: `48c0cdf`

Read `SE2B2-E1-EVALUATION-HANA.md`.

## Corrections

**B1 — Git Bash runner status**

Add a failing native regression before changing the runner:

```bash
exit() { echo shadowed; }; false
```

Make eval the final runner statement, with no post-evaluation status handling.

Preserve private environment variable removal before user source execution.

Verify direct Bash equivalence for exit-function shadowing, ordinary success/failure, explicit exit, exec, EXIT traps, set -e and multiline commands.

**B2 — Archived evidence**

Complete the existing archived implementation record with the actual original implementation report, decisions, checklist, commands, test counts, host/shell details and limitations.

Preserve the distinction between original implementation evidence and C1 verification. Do not reconstruct or invent missing evidence.

**Additional narrow correction**

Correct the Windows argument quoting helper's trailing-backslash handling and add deterministic regression coverage.

## Constraints

- No supervisor, custody or reader redesign.
- No SE2b.3 integration.
- No broader resolver or environment-policy changes.
- Preserve Hana's deferred findings.
- No full CI dispatch or resource stability campaign.

Run focused transport tests, affected Windows execution tests and AI library tests. Run shared-code Unix regressions only if shared code changes.

Complete the archived record before pushing.

Commit and push unmerged. Report the exact revision and verification evidence. Stop for Hana's C1 evaluation."C:\Users\ncode\Downloads\SE2B2-E1-EVALUATION-HANA.md"
```
