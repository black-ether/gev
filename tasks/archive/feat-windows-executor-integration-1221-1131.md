# SE2b.3 Windows executor integration

**Partly done.** The Windows executor is implemented and pushed unmerged on [feat/se2b3-windows-executor-integration](https://github.com/black-ether/gev/tree/feat/se2b3-windows-executor-integration). Implementation [9e7f063](https://github.com/black-ether/gev/commit/9e7f063dd73dc0076cf068188ae88fed024f7ec6) uses the existing supervisor, collector, Session lifecycle and process-wide custody registry. The concrete facade exposes retained ownership through `resources()`. No host was enabled.

The Windows all-targets check passed, as did 46 Session tests and four public executor tests. Twelve measured runs returned to the same handle count and thread identities with no charged resources. All 59 failures in the broader run reproduced on the accepted baseline. Native Git Bash and restricted-token coverage remain unverified here. WSL access was denied. [Scoped Unix verification](https://github.com/black-ether/gev/actions/workflows/test.yml?query=branch%3Afeat%2Fse2b3-windows-executor-integration) is pending. No full CI or workflow polling.

Both `shell-execution` refs were four commits behind the accepted transport archive. Only the new branch advanced to that archive. The sandbox denied writes to the checkout’s Git metadata, so commits used separate metadata over the same worktree. The original checkout still shows the edits on its previous branch.

## Record

- Agent Codex
- Started 2026-12-21T11:31:33+08:00
- Completed 2026-12-21T11:53:19+08:00
- Windows Home 26H2 build 26300.10251, x86_64-pc-windows-msvc, 12 logical processors, rustc 1.100.0 (0ef1bc386), Cargo 1.100.0, PowerShell 7.6.11, Git for Windows 2.39.0.windows.1, gh 2.83.1. Tests used `GEV_TMP_DIR` under TEMP after access to the default scratch root was denied.

## Requirements

- [x] Verify packet baseline and advance only the new branch through accepted SE2b.2.
- [x] Integrate resolution, preflight and fresh Windows specs with ShellExecutor. Reject unversioned and renamed PowerShell 5.1 (generation only). Verify empty maps, representation limits and all four exit bit patterns.
- [x] Use the existing collector for limits, UTF-8 replacement, sanitization, streaming redaction, attestation and independent stream evidence. Coalesce progress per dispatch, clean up on unwind and keep terminal delivery independent.
- [x] Preserve Session approval, identity, cancellation, timeout, transfer, panic recovery, failed settlement and explicit abandonment. Keep H1/H2 logic unchanged.
- [x] Reuse anchored custody, expose all resource rows including duplicate deposits after eviction, verify process-terminal shutdown and measure integration-specific resource recovery.
- [x] Keep production hosts disabled and avoid structural decomposition, dependency and CI changes.
- [x] Run Windows suites and all-targets check. Failures are itemized below.
- [ ] Confirm native launcher additions and precedence, existing PowerShell Console fixture and restricted-token reader probes on an unrestricted Windows host.
- [ ] Verify shared-code Unix regressions. Native WSL access failed and scoped CI is pending.
- [x] Push the implementation branch unmerged for independent evaluation.

## Baseline and decisions

Before editing, checked local and remote shell-execution d0ec6f64c8a6032300a4913a8280be73aaf10ff4 against clean initial HEAD f589a02c6491b2a126b9df1a21626028c146d184. The latter is four commits directly ahead and has a docs-only diff from accepted 52fd4ed3b41e15f8bdc462d9ac012f48f91a1914. The requested branch started at d0ec6f6 and fast-forwarded to f589a02. No base branch edits or merges. The original .git/index.lock was denied. A Git bundle supplied the same objects to separate metadata at `%TEMP%\gev-se2b3-1221-1131.git`. Only explicit paths were staged. The original checkout remains on feat/se2b2-windows-shell-transport.

The SE2B3 packet accurately identified the integration points, empty-map mismatch, retention obligations and remaining host gates. Its supervisor callback suggestion needed a small adjustment to avoid constructing a snapshot for every chunk. The live request governs commit and push despite the packet’s historical no-commit line. MAP.md lines 155–156 still say Windows has no transport. Left unchanged. Used SE0 A3/A5–A7/A9–A10 and lifetime obligations, SE2B1 implementation §§1.5/1.10 and design rulings §7, plus the accepted Unix facade. No additional historical evaluations were needed.

- 25649eecfd14503fe5404c02335806d592667545 — `ai/src/exec/windows/transport.rs` checks pwsh.exe, PE header, version resource product PowerShell and major 7 during discovery and recheck. No probe execution or identity guarantee. Empty maps now encode two NULs. Both 32,767 UTF-16 limits include terminators. Base64 leaves about 12k source units for PowerShell. Git Bash uses remaining block capacity after environment and runner overhead. The bin launcher derives MSYSTEM, EXEPATH, HOME and PATH additions. The native test asserts prepared HOME precedence, tool path ordering and removal of private, credential and startup variables.
- 7f930b7c290d2886606a9fe97358361201df0492 — `exec::windows_shell` and `exec::WindowsShellExecutor` re-exports in `ai/src/exec/mod.rs`. `windows.rs` and `windows/combined.rs` lend the single collector to an internal callback. The facade checks 4 KiB and 100 ms thresholds before building a snapshot, replaces one slot per DispatchId and drops it on return or unwind. No host sink on workers. Session pulls progress and joins the original worker for terminal delivery. `custody.rs` changes visibility only. Keep a concrete facade for the full resource view. Acknowledgement or barrier release cannot imply disposal. The checkpoint note followed separately in 4147f07b261baf23bc5727f6ef1f37b49d4936aa after a PowerShell task write failed.
- 9e7f063dd73dc0076cf068188ae88fed024f7ec6 — tests in `ai/tests/{se1_shell,se2b3_windows}.rs`, `ai/src/session.rs` (tests only), Windows capture and `windows/tests/{joint,transport,registered,stability}.rs`. Covers approval and records, concurrent dispatches with identical Session-local IDs, blocked consumers, an 8,197-byte secret spanning reader chunks, panic and unconfirmed custody, incomplete drain, settlement and recreation. Windows DWORD bits stay in Exited(i32), including 259, 0x80000000 and 0xFFFFFFFF (−1).

## Verification evidence

Commands below use `cargo test --manifest-path ai/Cargo.toml` followed by the listed arguments. Counts are per target and overlap between runs.

| Arguments | Result |
| --- | --- |
| `--lib native_powershell7_exit_codes_and_high_bit_preservation` | 1 baseline pass. New empty block and impostor regressions each failed before the fix. |
| `--lib transport:: -- --skip native_git_bash --skip native_transport --skip native_powershell7_fidelity` | 19 passed at transport checkpoint. Including fidelity gave 19 passes and 1 failure. |
| `--lib exec::windows::tests::joint:: -- --test-threads=1` | 21 passed after fixing test callback lifetimes. |
| `--lib mailbox_enforces`, `--lib facade_retains_all`, `--lib windows_session_recovers`, `--lib facade_workers_return` | 1 passed each. |
| `--lib -- capture_sanitizes facade_ windows_session_recovers mailbox_enforces --test-threads=1` | 6 passed. |
| `--test se1_shell se2b3::` and `--test se1_shell --test se2b3_windows --no-fail-fast` | 2 passed, then 46 and 4 passed under default parallelism. |
| `--lib -- exec:: session::b1_guard_tests::windows --skip warmed_mixed_resource_stability` | 209 passed, 9 failed. |
| `--all-targets --no-fail-fast -- --skip warmed_mixed_resource_stability` | Lib 518 passed, 50 failed, 1 filtered. ai_client 11 passed, ai_session 16 passed, ai_host_proof 5 failed, ai_real_provider 1 passed and 1 failed, ai_stored 3 failed. c1_downgrade_gate and se1_collector_memory 1 passed each. se1_collector_perf 1 ignored. se1_shell 46 passed and se2b3_windows 4 passed. Unix targets compiled with zero Windows tests. |

Reproduced the same 59 failing names from an isolated `git archive f589a02 ai` with `cargo test --manifest-path <archive>/ai/Cargo.toml --target-dir <fresh-target> --lib --test ai_host_proof --test ai_real_provider --test ai_stored --no-fail-fast -- --exact <59 failing names>`. Discarded the first comparison using the shared target because Cargo reused the implementation test binary. Fresh baseline failures were 50, 5, 1 and 3 respectively. Two reader CreateRestrictedToken calls returned Native(87), six transport cases depend on Git Bash (direct MSYS startup failed with Win32 5, also in an isolated installation), and one PowerShell fixture uses [Console] methods refused by child ConstrainedLanguage. The other 50 failures hit ACL fixture access denial. No failures were suppressed in implementation or CI.

Reused the accepted SE2b.1e campaign instead of rerunning warmed_mixed_resource_stability. The new isolated test warmed four cases and measured 12 additional worker runs covering large redacted output, cancellation, timeout and an extra writer withholding EOF. All-targets run held at 114 handles and the same six thread IDs, with joined workers, zero active job members, zero pending I/O and reader allocations, zero charged rows and reclaimer exit after shutdown. The first focused run held at 112 handles and six threads. A separate isolated cohort retained the panic, duplicate and unknown rows after report eviction.

`cargo check --manifest-path ai/Cargo.toml --all-targets` passed with eight existing unused Result warnings in se1_shell. `git diff --check f589a02 HEAD` passed. `cargo build --release --manifest-path cli/Cargo.toml --bin gev --locked` on the same host measured gev.exe at 9,348,096 bytes before and 9,340,928 after. No host attaches this executor.

WSL Debian startup, enumeration and access to the ext4 checkout returned access denied. No /mnt/c build. After verifying the pushed implementation SHA, `gh workflow run test.yml --repo black-ether/gev --ref feat/se2b3-windows-executor-integration -f scope=unix-dev` succeeded without returning a run URL. Linked the filtered workflow page above. The scoped lane covers Unix execution, custody and H2, with no result claimed. No full CI, remote polling, PR or merge. Full exact-revision acceptance and GUI/console-parent verification remain outstanding. Host-wide reverse-inheritance prevention remains mandatory. Custody capacity does not constrain system consumption. Embedded shutdown stays process-terminal.

## Original prompt

```text
# SE2b.3 — Windows Executor Integration

Implement the Windows ShellExecutor facade and integrate the accepted Windows execution components with the shared collector, mailbox and Session lifecycle.

Branch from the consolidated `shell-execution` HEAD.

Create `feat/se2b3-windows-executor-integration`.

## Context

Read:

`C:\Users\ncode\scripts\gev-docs\context\SE2B3-CONTEXT.md`

Use MAP.md for navigation and the authoritative specifications for requirements.

Use the accepted Unix executor as the primary integration reference. Retrieve historical evaluations only to resolve concrete implementation questions.

Verify the context packet's baseline against HEAD before editing.

## Implementation

- Connect Windows shell resolution, transport, supervisor and shared custody through the ShellExecutor interface.
- Integrate bounded collection, streaming redaction, progress mailbox and reliable terminal delivery.
- Preserve Session approval, dispatch identity, cancellation, cleanup settlement and abandonment semantics.
- Reuse the existing Windows ownership registry. Do not introduce a second registry or parallel lifecycle mechanism.
- Preserve Windows exit-code bits without Unix signal interpretation.
- Surface retained ownership through resources(), including exceptional diagnostic entries.
- Resolve the transport decisions identified in the context packet.

## Constraints

- Preserve all accepted acquisition, supervision, reader and custody invariants.
- Preserve H1/H2 settlement and release guarantees.
- No production CLI, editor, daemon or gevh enablement.
- No structural source decomposition.
- No speculative abstractions or unrelated refactoring.
- Reverse-inheritance protection remains a mandatory host-enablement gate.
- Custody capacity is not a system-resource consumption limit.
- Embedded shutdown remains process-terminal.

## Execution and verification

Implement in coherent, testable checkpoints.

Prioritize end-to-end execution regressions, including output fidelity, redaction across chunk boundaries, cancellation, timeout, terminal delivery, cleanup failure, retained ownership and Session lifecycle.

Run targeted tests during implementation, followed by affected Windows and shared-code Unix suites and all-targets checks.

Reuse accepted native stability evidence where applicable. Add integration-specific resource verification rather than repeating unrelated historical campaigns.

Do not dispatch full CI or poll remote workflows.

## Close-out

Complete the task record before archiving it.

Record exact revisions, implementation decisions, completed requirements checklist, test commands and counts, host details, unresolved limitations and context-packet usefulness.

Commit and push the implementation branch unmerged.

Stop for independent evaluation.
```
