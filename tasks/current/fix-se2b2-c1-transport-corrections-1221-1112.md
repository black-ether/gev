# SE2b.2-C1 — Transport Corrections

- Agent: Pi
- Started: 2026-12-21 11:12 +0800
- Completed: pending
- Branch: `feat/se2b2-windows-shell-transport`
- Implementation evaluated: `7daa8cc59edc340b7dda030f4f8f00eafac00b35`
- Archive revision: `48c0cdf`
- Evaluation: `C:\Users\ncode\Downloads\SE2B2-E1-EVALUATION-HANA.md`

## Report

- Outcome: implementation corrections complete; B2/archival/push pending.
- What changed:
  - Git Bash runner now ends with `eval -- "$__gev_internal_command"` as its final statement; post-evaluation status capture/unset/exit removed, private environment variable removal preserved before user source.
  - Added native regression `native_git_bash_runner_matches_direct_bash_semantics` first (failed before the runner fix with `Exited(0)` / `shadowed\n` instead of direct Bash `Exited(1)` / empty output), covering exit-function shadowing, ordinary success/failure, explicit exit, exec, EXIT traps, `set -e` and multiline commands against direct Bash.
  - Windows command-line quoting now doubles trailing backslashes before a closing quote; deterministic unit test covers quoted arguments with one/two trailing backslashes and a trailing backslash after an escaped quote.
- How: Narrow runner string and quoting-helper edits in `ai/src/exec/windows/transport.rs`; native and deterministic tests in `ai/src/exec/windows/tests/transport.rs` and the unit test module. No shared code, supervisor, custody, reader, resolver or environment-policy changes.
- Verification so far (Windows 11 Home 10.0.26300.10251, Git Bash 5.2.12, PowerShell 7.6.11, rustc/cargo 1.100.0): focused transport 24 passed; `exec::windows` 144 passed; AI library 562 passed; rustfmt and `git diff --check` clean.
- Left over: complete archived implementation record (B2), archive this task record, commit/push unmerged, independent C1 evaluation.

## Requirements checklist

- [x] B1: Add a failing native regression for `exit() { echo shadowed; }; false` before changing the runner; make `eval` the final runner statement with no post-evaluation status handling; preserve private-variable removal before user source; verify direct Bash equivalence for exit-function shadowing, ordinary success/failure, explicit exit, exec, EXIT traps, `set -e` and multiline commands.
- [ ] B2: Complete the archived implementation record with the actual original implementation report, decisions, checklist, commands, test counts, host/shell details and limitations, preserving the distinction between original implementation evidence and C1 verification without inventing evidence.
- [x] Additional narrow correction: fix the Windows argument quoting helper's trailing-backslash handling and add deterministic regression coverage.
- [x] Run focused transport tests, affected Windows execution tests and AI library tests; run shared-code Unix regressions only if shared code changes.
- [ ] Complete archived record before pushing; commit and push unmerged; report exact revision and verification evidence; stop for Hana's C1 evaluation.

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
