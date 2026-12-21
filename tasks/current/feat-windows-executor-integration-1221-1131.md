# SE2b.3 Windows executor integration

In progress. Codex started 2026-12-21T11:31:33+08:00.

## Checkpoints

- [ ] Validate PowerShell 7 metadata and Windows transport boundaries
- [x] Connect WindowsShellExecutor to shared custody, capture and dispatch mailboxes
- [x] Verify native Session delivery, transfer, settlement and resource stability
- [ ] Run affected Windows and Unix suites and all-targets checks

## Native integration

ai/tests/se1_shell.rs exercises real provider responses via the loopback stub, approval, stale decisions, all exit patterns, redaction, cancellation, timeout, reset, turn cancellation, drop and exactly-once records. ai/src/session.rs adds only an isolated test for cleanup failure, panic recovery, unconfirmed custody and explicit abandonment. Windows capture tests cover invalid UTF-8 and sanitization, byte/line boundaries, long split secrets, blocked progress, independent stream loss, shutdown and worker/resource recovery. The Git Bash environment fixture now uses the facade.

With cargo test --manifest-path ai/Cargo.toml, --lib windows_session_recovers and --lib facade_workers_return each passed 1, --test se1_shell se2b3:: passed 2. After final additions, --lib -- capture_sanitizes facade_ windows_session_recovers mailbox_enforces --test-threads=1 passed 6. --test se1_shell --test se2b3_windows --no-fail-fast passed 46 and 4. The isolated stability test warmed four cases and measured 12 joined worker runs (large redacted output, cancellation, timeout and withheld EOF). Handle counts and thread identities matched (112/6 initially, 114/6 on rerun), with zero pending I/O, reader allocations or charged rows after each run. The final shutdown refused a fresh facade. cargo check --manifest-path ai/Cargo.toml --all-targets passed with eight existing unused Result warnings in se1_shell.

## Facade

Transport checkpoint 25649eecfd14503fe5404c02335806d592667545. Facade checkpoint 7f930b7c290d2886606a9fe97358361201df0492 (this entry follows separately because a PowerShell write failed during commit). WindowsShellExecutor delegates all settlement to the anchored registry. Exposed exec::windows_shell and exec::WindowsShellExecutor, with resources() on the concrete facade. Capture passes a borrowed collector to a private callback so the 4 KiB and 100 ms thresholds precede snapshot allocation. Host sinks are ignored during execute. A guard removes the dispatch slot on return or unwind. No new forwarding workers, settlement states or persistence.

cargo test --manifest-path ai/Cargo.toml with --test se2b3_windows passed 4. With --lib exec::windows::tests::joint:: -- --test-threads=1 passed 21. With --lib mailbox_enforces and --lib facade_retains_all each passed 1, including isolated retention under report pressure. Repaired initial test-only closure lifetimes before these runs.

## Transport

Confirmed both regressions before fixing (single NUL, MZ impostor). Discovery, explicit paths and worker start now check the PE product name and major version via Windows version APIs without execution. Metadata remains a staleness guard. Empty maps encode two NULs. Keep Git's launcher, explicit HOME and launcher-derived MSYSTEM/EXEPATH/PATH, removal policy and exact 32,767 UTF-16 limits. Native launcher assertions require an unrestricted run.

With GEV_TMP_DIR under TEMP, cargo test --manifest-path ai/Cargo.toml --lib transport:: -- --skip native_git_bash --skip native_transport --skip native_powershell7_fidelity passed 19. Including the fidelity fixture gave 19 passes and 1 failure. Independent probes confirmed MSYS startup denied (Win32 5 even in isolated install) and child PowerShell ConstrainedLanguage rejects [Console] method calls. Baseline native PowerShell exit test passed.

## Baseline

Local and remote shell-execution d0ec6f64c8a6032300a4913a8280be73aaf10ff4 precede SE2b.2 by four commits. Branched from that head and advanced the new branch to the packet archive f589a02c6491b2a126b9df1a21626028c146d184 (initial clean checkout, docs-only diff from 52fd4ed3b41e15f8bdc462d9ac012f48f91a1914). No base branch change. The sandbox denied .git/index.lock, so the branch uses separate Git metadata over the same worktree.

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
