# SE2b.2 Windows Shell Transport

> Historical record. The original implementation report, decisions and
> checklist below preserve the evidence recorded for implementation revision
> `7daa8cc59edc340b7dda030f4f8f00eafac00b35`. The later C1 verification section
> records the corrective revision separately. Host/shell details absent from
> the original report are identified as missing, not reconstructed.

## Original implementation report (revision 7daa8cc)

- Outcome: done — implementation commit `7daa8cc59edc340b7dda030f4f8f00eafac00b35` on `feat/se2b2-windows-shell-transport` (baseline `d0ec6f64c8a6032300a4913a8280be73aaf10ff4`), pushed unmerged for independent evaluation. No full CI dispatch or native stability campaign was run.
- What changed:
  - Added `ai/src/exec/windows/transport.rs` (wired by `mod transport;` in `windows.rs`): Windows shell resolution (`ShellSelection`, `resolve_windows_shell`, `prepare_shell_and_env`), prepared-environment validation and sorted double-NUL UTF-16 block construction, Windows command-line quoting, UTF-16LE Base64 PowerShell 7 encoding, exact transport-limit validation, fresh `WindowsProcessSpec` translation (`spec_from_prepared`) and a thin `execute_prepared` helper over the accepted supervisor.
  - Resolution: explicit supported selection takes precedence (exact absolute path or supported name), then automatic verified native Git Bash, then PowerShell 7 `pwsh.exe`. PATH splits on `;`, trims quotes, skips empty/relative entries, and uses supplied-env case-insensitive lookup only (never process env). Git Bash requires the proper `<root>\bin\bash.exe` launcher inside a verified Git for Windows layout (`<root>\usr\bin\bash.exe` Git shell path and `<root>\cmd\git.exe` present, native PE headers); PATH `cmd\bin` Git layouts and known roots from supplied `ProgramFiles`, `ProgramFiles(x86)`, `ProgramW6432`, `LOCALAPPDATA\Programs` are supported. Raw `usr\bin\bash.exe`, arbitrary `bash.exe`, WSL paths (`System32`, `Sysnative`, `WindowsApps`) and unsupported executables are rejected; WSL is never auto-selected; explicit `sh`, unsupported shells, and PowerShell 5.1 (naming the deferred generation-only carve-out) refuse without substitution.
  - Git Bash: fixed constant runner passed as `--noprofile --norc -c <runner>` (no command text in argv), command carried only in `GEV_INTERNAL_SHELL_COMMAND`, variable unset before `eval --` of user source, exit status captured before cleanup/unset and returned unchanged. Covers >8 KiB commands (16 KiB native test) and leading `-`/`+` as command text rather than options.
  - PowerShell 7: `-NoLogo -NoProfile -NonInteractive -EncodedCommand <UTF-16LE Base64>`; no `-ExecutionPolicy Bypass`, no 5.1 substitution. UTF-8 output and native exit codes verified without a decoder.
  - Transport limits: command line and environment block are validated against the pinned 32,767 UTF-16 code-unit ceilings (command line including terminator, environment block including double NUL) on the exact representation before any custody reservation/acquisition. Errors name the limit and leak no command/environment content. No truncation, script-file fallback or automatic retry. Existing supervisor creation/console flags unchanged.
  - Environment: reusable Windows validation rejects empty names, `=`, NUL, ill-formed UTF-16 and case-insensitive duplicates content-free; block is case-insensitively sorted double-NUL UTF-16. Existing shared environment policy removes `BASH_ENV`/`ENV`, shell-behaviour controls, exported `BASH_FUNC_*%%`, credentials last, and preserves development/OS variables and `GIT_PAGER=cat`. `GEV_INTERNAL_SHELL_COMMAND` was added to `SUPERVISOR_INTERNAL_ENV_VARS` and is also removed from any prepared transport input before Git Bash injection, so prepared/ambient values cannot hijack it.
  - Tests: 10 deterministic unit tests in `transport.rs` and 13 deterministic/native tests in `windows/tests/transport.rs` covering resolver precedence/refusals/path ordering/WSL/arbitrary/layout/known roots, preparation policy and credentials/reserved variable, exact Git Bash and PowerShell boundaries, PowerShell args encoding, Git Bash quoting/Unicode/multiline/metacharacters/leading signs/long command/environment isolation, PowerShell UTF-8/near-limit/exit codes including high-bit `-1`, supervisor pinned fields/pre-spawn refusal/repeated fresh-spec runs/shared registry clean disposal/mixed shells/timeout.
  - No CLI/editor/daemon/gevh enablement, no SE2b.3 collector/mailbox/Session integration, no structural decomposition, no new crates, no supervisor redesign.
- How: Implemented Windows transport as a private child module of the accepted Windows supervisor, reusing `PreparedExecRequest`, `build_child_environment`, `env_names_equal`, `ResolvedShell`, `WindowsProcessSpec`, `WindowsOwnershipRegistry`, `execute_process` and existing exception/cleanup contracts. Deterministic fixtures use isolated temporary Git/PowerShell layouts; native tests use the real installed Git Bash and PowerShell 7 through the accepted supervisor with serialized fixture guard.
- Verification (exact implementation revision `7daa8cc59edc340b7dda030f4f8f00eafac00b35`):
  - `cargo test --manifest-path ai/Cargo.toml --lib transport --offline -- --test-threads=1`: 23 passed, 0 failed (13 transport integration + 10 transport unit).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows --offline -- --test-threads=1`: 143 passed, 0 failed, 37.57s (includes all Windows supervision/custody/reader/stability and new transport tests).
  - `cargo test --manifest-path ai/Cargo.toml --lib --offline`: 561 passed, 0 failed, 37.22s.
  - `cargo test --manifest-path ai/Cargo.toml --offline --test se1_shell --test se1_collector_memory --test se1_collector_perf`: se1_shell 44 passed, se1_collector_memory 1 passed, se1_collector_perf 1 ignored (release-only), exit 0.
  - `cargo check --manifest-path ai/Cargo.toml --locked --offline --all-targets`: exit 0; only the 8 pre-existing unused-result warnings in `se1_shell.rs`.
  - Shared-code Unix regressions (because `ai/src/exec/mod.rs` changed) at the same revision in the native ext4 WSL worktree with `CARGO_TARGET_DIR=/home/blacketherjojo/src/gev/target`: lib 450 passed; `se1_shell` 44 passed; `se2a2_unix` 18 passed; `se2a3_unix` 51 passed. The first `se2a3_unix` run inherited WSL `HTTP_PROXY`/`http_proxy` and failed 15 stub-server tests with HTTP 500/timeouts; rerunning with proxy variables unset passed all 51 — environment artefact, not a code failure.
  - `rustfmt --edition 2021 --check` on the two new files and `git diff --check`: clean. No new warnings in the new code.
  - Host/shell details: the original implementation report did not record the host or shell versions; they are not reconstructed here. C1 measurements are recorded separately below.
- Left over / unresolved limitations:
  - Real-host hands-on console/no-popup, GUI vs console parent, and full user-machine Git Bash/PowerShell install variants (including non-default Git roots) remain for Jo/SE2b acceptance; no console flag was added per scope.
  - Environment transport ceiling is pinned conservatively to the documented 32,767 UTF-16 code-unit Windows environment-block limit; modern Windows may accept larger blocks, and this is intentionally tighter than the separate 128 KiB proposal source bound.
  - Git Bash is pinned to the `<root>\bin\bash.exe` wrapper (which establishes MSYS PATH/coreutils and adds its own launcher variables such as `MSYSTEM`/`HOME`/`EXEPATH`); raw `usr\bin\bash.exe` is used only as layout verification and is refused as a selected launcher. Explicit Git Bash names/paths are exact and never silently normalized.
  - PowerShell 5.1 execution remains deferred/generation-only; `cmd`, `zsh`, `fish`, explicit `sh` and WSL execution remain unsupported in V1.
  - SE2b.3 (collector/mailbox/Session integration and SHellExecutor), host-wide reverse-inheritance host gate, high-bit `u32` exit contract ruling at integration boundary, and production host enablement remain out of scope. `execute_prepared` is a transport/supervisor helper only and does not claim collector/redaction integration.
  - No full CI dispatch (`scope=full`) or repeated native resource stability campaign was run, as instructed; independent evaluation remains.

## C1 verification (corrective implementation revision 52fd4ed3b41e15f8bdc462d9ac012f48f91a1914)

- Evaluation: `SE2B2-E1-EVALUATION-HANA.md` at implementation revision `7daa8cc59edc340b7dda030f4f8f00eafac00b35`, archive revision `48c0cdf`.
- B1 — Git Bash runner status: `GIT_BASH_RUNNER` now reads the command into a shell variable, unsets `GEV_INTERNAL_SHELL_COMMAND` before user source, and ends with `eval -- "$__gev_internal_command"` as its final statement. No post-evaluation status handling or `exit` remains for user source to shadow. Private-variable removal before user source and its absence from the user command environment remain verified.
  - Regression added before the runner change: `native_git_bash_runner_matches_direct_bash_semantics` in `ai/src/exec/windows/tests/transport.rs`. It first failed on `exit() { echo shadowed; }; false` with transport `Exited(0)` and output `shadowed\n` against direct Bash `Exited(1)` and empty output; it passes after the fix.
  - It compares transport outcome and output to direct `bash --noprofile --norc -c` for nine cases: exit-function shadowing, ordinary success, ordinary failure, explicit `exit 7`, `exec` replacement (nested Bash `exit 9`), EXIT trap preserving status, EXIT trap overriding status to 3, `set -e`, and multiline commands.
- Additional narrow correction — Windows argument quoting helper: `push_windows_quoted_arg` now doubles backslashes immediately before the closing quote. Deterministic unit test `command_line_quoting_handles_spaces_quotes_and_trailing_backslashes` covers quoted arguments ending in one or two backslashes and a trailing backslash after an escaped quote; unquoted arguments are unchanged.
- Verification at corrective implementation revision `52fd4ed3b41e15f8bdc462d9ac012f48f91a1914` (Windows host):
  - `cargo test --manifest-path ai/Cargo.toml --lib transport --offline -- --test-threads=1`: 24 passed, 0 failed (14 integration + 10 unit; includes the new native regression).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows --offline -- --test-threads=1`: 144 passed, 0 failed, 36.43s.
  - `cargo test --manifest-path ai/Cargo.toml --lib --offline -- --test-threads=1`: 562 passed, 0 failed, 57.35s.
  - `rustfmt --edition 2021 --check` on the two changed Rust files and `git diff --check`: clean.
  - No shared-code files changed (only `ai/src/exec/windows/transport.rs` and `ai/src/exec/windows/tests/transport.rs` plus records), so no Unix shared-code regressions were required.
- Host/shell details measured for C1 on the development host (not retroactively attributed to the original implementation report, which did not record them): Windows 11 Home `10.0.26300.10251` x86_64-pc-windows-msvc; rustc/cargo `1.100.0`; Git Bash `C:\Program Files\Git\bin\bash.exe`, `GNU bash, version 5.2.12(1)-release (x86_64-pc-windows-msys)`; PowerShell `7.6.11`; `git version 2.39.0.windows.1`.
- Hana's deferred findings are preserved unchanged: `pwsh` name+PE identification; ~32k UTF-16 Git Bash / ~12k source-character PowerShell effective Windows command ceilings below the 128 KiB proposal bound; undocumented/unasserted Git Bash launcher-added environment and PowerShell startup variables not policy-removed; console creation unverified for GUI/console parents; SE2b.3 integration obligations retained. No supervisor/custody/reader redesign, resolver/environment-policy change, SE2b.3 integration, full CI dispatch or stability campaign was performed.

## Original decisions (revision 7daa8cc)

- Pin Git Bash resolution to known Git for Windows install roots (`bin\bash.exe` launcher with `usr\bin\bash.exe` and `cmd\git.exe` install layout) and verified native PATH candidates; reject WSL paths (`System32`, `Sysnative`, `WindowsApps`) and arbitrary `bash.exe`.
- Fixed Git Bash runner: `--noprofile --norc -c <constant runner>`, command transported only through `GEV_INTERNAL_SHELL_COMMAND`, private env variable removed from user shell env/exports before evaluation (`eval --`), status preserved across cleanup.
- PowerShell 7: `-NoLogo -NoProfile -NonInteractive -EncodedCommand <UTF-16LE Base64>`; UTF-16 code-unit command-line ceiling enforced pre-spawn.
- Reserve/remove `GEV_INTERNAL_SHELL_COMMAND` from prepared environment source/additions; inject only inside Git Bash transport.
- No console creation flag change; no new crates; no CLI/editor/daemon/gevh enablement; no SE2b.3 integration.

## Original requirements checklist (revision 7daa8cc)

- [x] Windows resolver: explicit selection precedence, verified native Git Bash then pwsh discovery, PATH ordering/empty/relative skip, WSL and arbitrary bash rejection, explicit sh/unsupported/5.1 refusal.
- [x] Git Bash fixed runner transport with `GEV_INTERNAL_SHELL_COMMAND`, private-variable removal, quoting/multiline/metacharacter/Unicode fidelity, >8 KiB commands.
- [x] PowerShell 7 UTF-16LE Base64 EncodedCommand transport and exact constant args.
- [x] Exact transport limits (command line, env block) validated pre-acquisition without truncation/script fallback/retry.
- [x] Environment block: complete explicit map, Windows case-insensitive filtering, credentials last, reserved private variable handling, sorted double-NUL UTF-16, malformed rejection.
- [x] Exit codes preserve Windows bits/shell semantics without Unix signal interpretation.
- [x] Supervisor integration: pinned fields, fresh spec per attempt, SpawnFailed pre-spawn with no reservation/spawn, shared registry, clean cleanup/no leaks.
- [x] Native and deterministic tests, focused + AI library + SE1 + all-targets verification; affected Unix regressions run.
- [x] Task record archived and branch committed/pushed unmerged.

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

- Agent: Codex
- Started: 2026-12-21 10:33 +0800
- Completed: 2026-12-21 10:58 +0800
- Branch: `feat/se2b2-windows-shell-transport`, baseline `d0ec6f64c8a6032300a4913a8280be73aaf10ff4`, implementation revision `7daa8cc59edc340b7dda030f4f8f00eafac00b35`.
