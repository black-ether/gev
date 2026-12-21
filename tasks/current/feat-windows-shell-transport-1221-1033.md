# SE2b.2 Windows Shell Transport

- Agent: Codex
- Started: 2026-12-21 10:33 +0800
- Completed: pending
- Branch: `feat/se2b2-windows-shell-transport`, baseline `d0ec6f64c8a6032300a4913a8280be73aaf10ff4`.

## Original prompt

```text
# SE2b.2 — Windows Shell Transport

Implement Windows shell resolution and command transport.

Baseline: `d0ec6f6` on `shell-execution`.

Create branch `feat/se2b2-windows-shell-transport`.

Read:

`C:\Users\ncode\scripts\gev-docs\context\SE2B2-CONTEXT.md`

Use MAP.md for general navigation and the authoritative specifications for requirements. No historical custody evaluation sweep.

## Decisions

- Explicit supported shell selection takes precedence.
- Automatic Windows selection prefers verified native Git Bash, then PowerShell 7.
- Reject WSL launchers, unsupported shells and explicit sh. No silent fallback for explicit selections.
- Use a fixed Git Bash runner with command text transported through `GEV_INTERNAL_SHELL_COMMAND`. Remove the private variable before executing user commands.
- Verify the runner's quoting, multiline behaviour, environment isolation and exit-code propagation.
- PowerShell 7 uses UTF-16LE Base64 EncodedCommand.
- Validate actual transport limits before native acquisition. No truncation, temporary script fallback or automatic retry.
- Preserve existing console creation behaviour unless a concrete requirement demonstrates otherwise.
- Preserve all Windows exit-code bits without Unix signal interpretation.

## Scope

Prefer a separate `windows/transport.rs` module.

Reuse existing request, environment and supervisor interfaces.

Preserve accepted acquisition, custody, reader, cleanup and supervision invariants.

Do not enable shell execution in CLI, editor, daemon or gevh. Do not implement SE2b.3 or structural decomposition.

## Verification

Add focused deterministic and native transport tests covering:

- Resolution, precedence, unsupported executables and WSL exclusion.
- Quotes, Unicode, multiline commands and shell metacharacters.
- Long commands beyond the known Git Bash argv truncation boundary.
- Actual transport size limits and pre-acquisition refusal.
- Environment filtering, credential exclusion and private-variable removal.
- Exit-code preservation.
- Integration with the accepted Windows supervisor.

Run focused Windows transport and supervision tests, affected AI library and SE1 tests, and all-targets checks.

Run affected Unix regressions only if shared code changes.

No full CI dispatch or repeated native resource stability campaign.

Archive the implementation record, exact revision, decisions, test evidence and unresolved limitations.

Commit and push the implementation branch unmerged. Stop for independent evaluation.
```

## Decisions

- Pin Git Bash resolution to known Git for Windows install roots (`bin\bash.exe` launcher with `usr\bin\bash.exe` and `cmd\git.exe` install layout) and verified native PATH candidates (`bash.exe` under a matching layout); reject WSL paths (`System32`, `Sysnative`, `WindowsApps`) and arbitrary `bash.exe`.
- Fixed Git Bash runner: `--noprofile --norc -c <constant runner>`, command transported only through `GEV_INTERNAL_SHELL_COMMAND`, private env variable removed from user shell env/exports before evaluation, status preserved across cleanup.
- PowerShell 7: `-NoLogo -NoProfile -NonInteractive -EncodedCommand <UTF-16LE Base64>`; UTF-16 code-unit command-line ceiling enforced pre-spawn.
- Reserve/remove `GEV_INTERNAL_SHELL_COMMAND` from prepared environment source/additions; inject only inside Git Bash transport.
- No console creation flag change; no new crates; no CLI/editor/daemon/gevh enablement; no SE2b.3 integration.

## Requirements checklist

- [ ] Windows resolver: explicit selection precedence, verified native Git Bash then pwsh discovery, PATH ordering/empty/relative skip, WSL and arbitrary bash rejection, explicit sh/unsupported/5.1 refusal.
- [ ] Git Bash fixed runner transport with `GEV_INTERNAL_SHELL_COMMAND`, private-variable removal, quoting/multiline/metacharacter/Unicode fidelity, >8 KiB commands.
- [ ] PowerShell 7 UTF-16LE Base64 EncodedCommand transport and exact constant args.
- [ ] Exact transport limits (command line, env block) validated pre-acquisition without truncation/script fallback/retry.
- [ ] Environment block: complete explicit map, Windows case-insensitive filtering, credentials last, reserved private variable handling, sorted double-NUL UTF-16, malformed rejection.
- [ ] Exit codes preserve Windows bits/shell semantics without Unix signal interpretation.
- [ ] Supervisor integration: pinned fields, fresh spec per attempt, SpawnFailed pre-spawn with no reservation/spawn, shared registry, clean cleanup/no leaks.
- [ ] Native and deterministic tests, focused + AI library + SE1 + all-targets verification; affected Unix regressions if shared code changes.
- [ ] Task record archived and branch committed/pushed unmerged.

## Report

Pending.
