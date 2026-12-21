# SE2b.3 Windows executor integration

**Complete; accepted, full CI passed and consolidated into `shell-execution`.** Independent evaluation by Hana returned **ACCEPT** (SE2B3-E1). Production implementation [9e7f063](https://github.com/black-ether/gev/commit/9e7f063dd73dc0076cf068188ae88fed024f7ec6) on [feat/se2b3-windows-executor-integration](https://github.com/black-ether/gev/tree/feat/se2b3-windows-executor-integration) uses the existing supervisor, collector, Session lifecycle and process-wide custody registry. The concrete `WindowsShellExecutor` facade exposes retained ownership through `resources()`. No production host was enabled. Verification archive: [bbf65c6](https://github.com/black-ether/gev/commit/bbf65c6b26e38349a7e386a016572466b5465047). C1 fixture-only correction: [2d9e360](https://github.com/black-ether/gev/commit/2d9e3606c8ced66a2d82c1dc83d023017401a84c), which changed only the Git Bash transport test fixture's prepared `TEMP`/`TMP` environment and changed no production or packaging inputs. Full test workflow run `50732629635` passed 12/12 at `2d9e360`; release packaging run `50727500423` passed at `bbf65c6` and is retained because C1 changed no production or packaging inputs. The accepted revisions were consolidated into `shell-execution`, whose clean baseline is `2d9e3606c8ced66a2d82c1dc83d023017401a84c`. Native Windows verification on an unrestricted host passed in full, including native Git Bash launcher/precedence isolation, PowerShell 7 fidelity and restricted-token reader checks. Scoped Unix CI run `50724005707` and affected shared-code Unix tests in native ext4 WSL passed. GUI/console-parent console-creation verification remains outstanding, and no host attaches this executor.

Historical implementation notes: initial implementation was pushed unmerged four commits ahead of `shell-execution`/`feat/se2b2-windows-shell-transport`; sandbox restrictions forced separate Git metadata and left native Git Bash/restricted-token probes, WSL access and scoped Unix verification pending at that time. Those initial limitations were resolved by the verification-completion, C1 and closeout records below.

## Record

- Agent Codex
- Started 2026-12-21T11:31:33+08:00
- Completed 2026-12-21T11:53:19+08:00
- Windows Home 26H2 build 26300.10251, x86_64-pc-windows-msvc, 12 logical processors, rustc 1.100.0 (0ef1bc386), Cargo 1.100.0, PowerShell 7.6.11, Git for Windows 2.39.0.windows.1, gh 2.83.1. Tests used `GEV_TMP_DIR` under TEMP after access to the default scratch root was denied.

## Independent acceptance and closeout

- Evaluator: Hana
- Verdict: ACCEPT (SE2B3-E1)
- Production implementation: `9e7f063dd73dc0076cf068188ae88fed024f7ec6`
- Verification archive: `bbf65c6b26e38349a7e386a016572466b5465047`
- C1 fixture-only correction: `2d9e3606c8ced66a2d82c1dc83d023017401a84c`
- Full CI: test workflow run `50732629635`, 12/12 jobs passed at `2d9e3606c8ced66a2d82c1dc83d023017401a84c`
- Release packaging: run `50727500423` passed at `bbf65c6b26e38349a7e386a016572466b5465047`; retained because C1 changed no production or packaging inputs
- Consolidation: consolidated into `shell-execution`; clean baseline `2d9e3606c8ced66a2d82c1dc83d023017401a84c`
- Unchanged host gates: production hosts remain disabled; GUI/console-parent console-creation verification, host-wide reverse-inheritance protection on Windows, the non-capacity view of custody, and process-terminal embedded shutdown remain outstanding as recorded below.

## Requirements

- [x] Verify packet baseline and advance only the new branch through accepted SE2b.2.
- [x] Integrate resolution, preflight and fresh Windows specs with ShellExecutor. Reject unversioned and renamed PowerShell 5.1 (generation only). Verify empty maps, representation limits and all four exit bit patterns.
- [x] Use the existing collector for limits, UTF-8 replacement, sanitization, streaming redaction, attestation and independent stream evidence. Coalesce progress per dispatch, clean up on unwind and keep terminal delivery independent.
- [x] Preserve Session approval, identity, cancellation, timeout, transfer, panic recovery, failed settlement and explicit abandonment. Keep H1/H2 logic unchanged.
- [x] Reuse anchored custody, expose all resource rows including duplicate deposits after eviction, verify process-terminal shutdown and measure integration-specific resource recovery.
- [x] Keep production hosts disabled and avoid structural decomposition, dependency and CI changes.
- [x] Run Windows suites and all-targets check. Failures are itemized below.
- [x] Confirm native Git Bash launcher additions, precedence and environment isolation on an unrestricted Windows host.
- [x] Confirm PowerShell 7 fidelity/exit-code behavior and the existing PowerShell Console fixture on an unrestricted Windows host.
- [x] Confirm restricted-token reader probes on an unrestricted Windows host.
- [ ] Verify GUI/console-parent console-creation behaviour on Windows (host-enablement gate; remains outstanding).
- [x] Verify shared-code Unix regressions via scoped Unix CI `50724005707`, affected shared-code `se1_shell` tests in native ext4 WSL, and full CI at `2d9e360` (12/12 passed).
- [x] Push the implementation branch unmerged for independent evaluation.
- [x] Independent evaluation returned ACCEPT (Hana SE2B3-E1).
- [x] Full CI run `50732629635` passed 12/12 at `2d9e360`; release packaging `50727500423` at `bbf65c6` retained.
- [x] Consolidated accepted revisions into `shell-execution` at `2d9e360`.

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

## Verification completion (2026-12-21T12:12+08:00)

Verification only; no production code changes. Started 2026-12-21T12:08+08:00, completed 2026-12-21T12:12+08:00.

- Checkout/revisions: branch `feat/se2b3-windows-executor-integration` at clean `624aafadf6cc08edddfd483c5a7ebb8b24424707`, matching `origin/feat/se2b3-windows-executor-integration`. The only diff from implementation `9e7f063dd73dc0076cf068188ae88fed024f7ec6` is the task-record archive move, so tested production/test content is exactly `9e7f063`. `git diff --check` passed for `f589a02..9e7f063` and `9e7f063..624aafa`. `shell-execution` remains `f589a02c6491b2a126b9df1a21626028c146d184`.
- Host details (Windows): Windows 11 Home `10.0.26300.10251`, x86_64-pc-windows-msvc, 12 logical processors; rustc/cargo `1.100.0`; PowerShell `7.6.11`; Git Bash `GNU bash, version 5.2.12(1)-release (x86_64-pc-msys)`; git `2.39.0.windows.1`; gh `2.83.1`. Unrestricted native host; no sandbox failures.
- Native Windows transport/launcher/fidelity: `cargo test --manifest-path ai/Cargo.toml --lib transport:: -- --test-threads=1` — 27 passed, 0 failed (16 transport integration + 11 transport unit). All native Git Bash launcher/precedence/isolation tests passed, including prepared `HOME` precedence, launcher-derived `MSYSTEM`/`EXEPATH` and PATH ordering, removal of private/credential/startup variables, and direct-Bash equivalence. Both native PowerShell 7 fidelity/exit-code tests passed, including empty-map double-NUL, versioned PE checks, Unicode/multiline UTF-8 and near-limit command line.
- Restricted-token reader tests: `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::reader::tests:: -- --test-threads=1` — 27 passed, 0 failed. Includes native ACL denial/open protection, `native_reduced_privilege_logon_can_connect` and `native_restricting_sid_outside_logon_is_denied_writer`; the previous `CreateRestrictedToken` Native(87) failures did not reproduce on the unrestricted host.
- Native AI library + all-targets: `cargo test --manifest-path ai/Cargo.toml --all-targets --no-fail-fast -- --skip warmed_mixed_resource_stability` — lib 568 passed, 0 failed, 1 filtered; ai_client 11 passed; ai_host_proof 5 passed; ai_real_provider 2 passed; ai_session 16 passed; ai_stored 3 passed; c1_downgrade_gate 1 passed; se1_collector_memory 1 passed; se1_collector_perf 0 passed, 1 ignored; se1_shell 46 passed (including 2 native `se2b3::` tests); se2b3_windows 4 passed; Unix-only targets compiled with 0 tests. All previously failing library and integration targets now pass: 0 failures across the run. Integration-specific `exec::windows::tests::stability::facade_workers_return_to_warm_baseline_and_shutdown_closes_admission` passed with 12 measured runs returning to the warm baseline of 122 handles and the same six thread IDs. The historical `warmed_mixed_resource_stability` campaign was intentionally skipped per instruction; existing resource evidence is reused.
- Scoped Unix CI run `50724005707`: workflow `test`, dispatch, branch `feat/se2b3-windows-executor-integration`, headSha `9e7f063dd73dc0076cf068188ae88fed024f7ec6`, conclusion `success`. Only the `unix-dev` lane ran (Ubuntu, macOS 15, macOS 15 Intel); full-only test/lifecycle/installer jobs were skipped. All steps passed: Ubuntu 553 tests (5 probes, 17 supervision, 5 reclamation, 18 transport, 51 integration/custody, 7 H2, 450 lib); macOS 15 and macOS 15 Intel 541 each (5, 17, 5, 14, 48, 7, 445). This is corrective scope, not full milestone acceptance.
- Missing affected Unix coverage in native ext4 WSL: WSL2 Debian 13 (`Linux 6.6.87.2-microsoft-standard-WSL2` x86_64, 12 logical processors, rustc/cargo `1.98.1`). Used detached worktree at `9e7f063dd73dc0076cf068188ae88fed024f7ec6` on ext4, `CARGO_TARGET_DIR=/home/blacketherjojo/src/gev/target`, with `HTTP_PROXY`/`HTTPS_PROXY`/lowercase proxies set to `http://127.0.0.1:9910` and `NO_PROXY`/`no_proxy=localhost,127.0.0.1`. Command `cargo test --manifest-path ai/Cargo.toml --no-fail-fast --test se1_shell --test se2b3_windows`: `se1_shell` 44 passed, 0 failed (2 Windows-only tests absent); `se2b3_windows` 0 tests (Windows-only); 8 pre-existing unused-Result warnings. Temporary worktree removed afterward; existing native checkout with pre-existing unrelated modifications was left untouched.
- SE2b.2 CI revision checks: run `50720494385` (`test`, dispatch) is at `f589a02c6491b2a126b9df1a21626028c146d184` on `feat/se2b2-windows-shell-transport`, conclusion `success`, with all 12 full-matrix test/lifecycle/installer jobs successful and `unix-dev` skipped. Run `50720502964` (`release packaging`, dispatch) is at the same `f589a02c6491b2a126b9df1a21626028c146d184`, conclusion `success`, with all four package targets and `assemble` successful and `publish` skipped as expected for a non-tag dispatch.
- Remaining limitations: full `scope=full` CI acceptance at the exact implementation revision remains outstanding; scoped `unix-dev` plus local native evidence does not replace it. GUI/console-parent console-creation behavior remains unverified. Production hosts stay disabled; host-wide reverse-inheritance prevention, the non-capacity view of custody, and process-terminal embedded shutdown remain mandatory host-enablement constraints. Independent evaluation remains.

## Closeout supersession

The verification-completion limitations above were recorded before final acceptance. Production implementation `9e7f063` received independent ACCEPT (Hana SE2B3-E1). Full `scope=full` CI run `50732629635` passed 12/12 at `2d9e360` (including the C1 fixture-only correction); release packaging run `50727500423` passed at `bbf65c6` and remains valid because C1 changed no production or packaging inputs. The accepted revisions were consolidated into `shell-execution` at `2d9e360`. GUI/console-parent console-creation verification remains outstanding as a separate host-enablement gate.
