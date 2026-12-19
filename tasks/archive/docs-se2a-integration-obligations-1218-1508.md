# SE2a Integration Obligations (from SE2a.1)

- Agent: Ether
- Started: 2026-12-18 15:08 +0800
- Completed: 2026-12-18 15:08 +0800 (record created at consolidation; the obligations themselves are open and are NOT implemented here)
- Status: SE2a.1 accepted (Hana SE2a.1-C2-E2, ACCEPT) at implementation `0b3b850d42211b20ec9cf868eff99458293551bc`, consolidated into `shell-execution` by merge `47b36b0`. Acceptance covers the **Unix supervision foundation only**; the executor module (`ai/src/exec/unix.rs`) remains unwired — no Session, collector or host enablement is implied by the acceptance.

## Sources (exact references)

- Ether forensic evaluation of the original SE2a.1: `SE2A1-FORENSIC-EVALUATION-ETHER.md` (evaluated implementation `aba5c8e4f3ac9afaa24ab44d0a6ed2b6b98d8c93`), delivered 2026-12-18 with the evaluation pack.
- Hana forensic evaluation: `SE2A1-FORENSIC-EVALUATION-HANA.md` (same evaluated revision; B1/B2 identified as demonstrated blockers by both evaluators).
- Hana C1 evaluation: `SE2A1-C1-E1-HANA.md` — verdict NOT-YET on C1 candidate `0fd7fe731aaff0b801ae7e7e80ecbf4d3df4ffa7`.
- Hana C2 evaluation: SE2a.1-C2-E2 — verdict **ACCEPT** at `0b3b850d42211b20ec9cf868eff99458293551bc` (relayed by Jojo, 2026-12-18 15:08 +0800).
- C1 record: `tasks/archive/fix-se2a1-c1-descriptor-custody-1218-1112.md` (incl. the C2 erratum on handshake terminology).
- C2 record: `tasks/archive/fix-se2a1-c2-unified-cleanup-1218-1315.md`.
- CI at the accepted revision: targeted run 50233522985 (`scope=unix-dev`) 3/3; full run 50233932757 (`scope=full`) 12/12, attempt 1.
- Code: `ai/src/exec/unix.rs` at `0b3b850` (`execute_process`, `cleanup_owned_with_budget`, `OwnedProcess::drop_custody`, `OutputReader::final_drain`).

## Mandatory integration obligations

These must be resolved, or explicitly accepted by Jojo, before the executor is enabled in a host (Session/collector/daemon/editor). They are obligations of the *integrating* work (SE2a.2/SE2a.3 and host enablement), not of SE2a.1.

1. **Signal inheritance and timeout-domain enforcement.** Executed children inherit the host process's signal mask and ignored dispositions; SE2a.1 never evaluated behaviour under a non-default host signal state (Ether evaluation, unverified items). An inherited `SIG_IGN` for SIGTERM changes escalation timing assumptions, and an inherited blocked mask carries into the child. Separately, the supervisor's deadlines bind only its own waits: time inside the output consumer is outside deadline/cancellation enforcement (measured in the Ether evaluation: a 3.003 s blocking consumer against a 200 ms timeout, outcome honestly reported as TimedOut). The integrating host must decide disposition/mask sanitisation for children and must enforce the documented bounded/nonblocking consumer contract (stated on `execute_process`).
2. **Host-wide descriptor isolation.** SE2a.1's isolation covers `execute_process` callers only: atomic CLOEXEC creation on Linux and executor serialisation on macOS (module docs, `ai/src/exec/unix.rs`). Unrelated host code that creates descriptors without CLOEXEC, or forks outside the executor, can still leak descriptors into executed children. This residual window must be resolved or explicitly accepted before host enablement; SE2a.1 does not claim host-wide isolation.
3. **SIGCHLD and foreign-reaper exclusion.** Executor ownership is established by observing the leader as *our* unreaped child (`waitid`). A host that sets `SIGCHLD` to `SIG_IGN`, enables auto-reaping, or reaps children it does not own destroys that establishment; per the C2 ownership-loss ruling the executor then stops signaling and reports `Failed` rather than risk a recycled identity. The host integration must guarantee this exclusion for the executor's children.
4. **Unresolved-process custody contract.** The accepted executor contract cannot transfer an unresolved owned process to the caller: `ExecResult`/`CleanupStatus` can report failure but carry no process handle (contract mismatch recorded in the C2 record, §3). Before host enablement, decide: extend the contract so a Session-level custodian can adopt an unresolved process, or explicitly accept the current best-effort Drop/thread behaviour as the final custody story.
5. **Custody-thread registry, completion reporting, barrier release and host-exit policy.** Reclamation threads spawned by the Drop custody transfer are detached and unregistered: no registry, no completion reporting, no join/barrier at shutdown, and a host exit while one is mid-cleanup abandons its group to init. Integration must define whether custody threads are registered and tracked, how completion is reported, what releases any barrier, and what the host-exit policy is (drain, join with bound, or documented abandonment).
6. **Failed cleanup resource identification.** `CleanupStatus::Failed` carries a prose reason only; the identity of what remains (leader pid, process group, surviving members) is not surfaced in structured form. The integrating host needs a defined way to identify failed-cleanup resources for logging, alerting and any manual or automated follow-up.
7. **Final-drain truncation accounting.** `OutputReader::final_drain` caps post-cleanup delivery (`FINAL_DRAIN_MAX_BYTES`, `FINAL_DRAIN_BOUND`) and silently drops the remainder. The SE2a.3 collector integration must surface truncation accounting (delivered vs dropped) so partial output is never presented as complete.
8. **Hidden second Drop cleanup attempt.** After `execute_process` returns — including with `CleanupStatus::Failed` — the `OwnedProcess` value drops and `drop_custody` runs a second bounded cleanup/transfer attempt that is invisible in the returned result. Callers must not treat the returned cleanup status as the final custody state; integration must make this explicit or restructure ownership so the reported result is final.

## Deferred reliability debt

Recorded for completeness; not blocking integration design, to be addressed when the relevant code is next touched or when the concern becomes load-bearing.

9. **Misleading `Finished` documentation.** `CustodyOutcome::Finished` is documented as a "confirmed end state", but it also covers sequences that ended `Failed` (e.g. ownership lost). The variant name/doc overstates the guarantee; reword or rename when next touching the module. No behavioural impact.
10. **Final-drain panic test staging.** `panicking_consumer_in_final_drain_keeps_custody` (`ai/tests/se2a1_unix_reclamation.rs`) stages an escaped pipe-holder whose marker is intended for the final drain, but under scheduling variation a cleanup drain can deliver it instead. Both drains run inside the same unwind-custody region, so the custody assertion is unaffected; the test does not, however, prove final-drain-specific delivery.
11. **Enumeration and process-identity reliability.** Previously recorded in the Ether forensic evaluation and the C1/C2 records: the macOS `group_live_members` fallback counts a pid without a pgid recheck when `proc_pidinfo` fails; the Linux enumeration silently skips unreadable `/proc` entries (e.g. under hidepid); and `waitid`-based ownership establishment can alias a pid recycled by the same parent after a foreign reap (a pidfd held from fork would pin the identity and was not adopted). Revisit if these become load-bearing for a host guarantee.

## Scope note

This record creates obligations for future integration work only. Nothing in it was implemented during the SE2a.1 consolidation, and it does not initiate a corrective cycle for SE2a.1, which is closed by the C2-E2 acceptance.

## SE2a.3-C1 update (2026-12-19, implementation `171477c`)

After the independent SE2A3-E1 evaluation rejected `84d8dcf`, C1 corrected the
integration obligations. Detailed code references and regression evidence are
in `tasks/archive/fix-se2a3-c1-corrections-1219-2311.md`.

| # | Status at SE2a.3-C1 | Note |
|---|---|---|
| 1 | RESOLVED for integration | MailboxSink for all executors incl. mock; throttled Unix callback; bounded consumer measured previously. |
| 2 | REMAINS PER-HOST GATE | Host-wide CLOEXEC/descriptor audit required at SE3/SE4; no host-wide claim. |
| 3 | RESOLVED at executor level | Pre-spawn SIGCHLD refusal retained; pre-signal ownership revalidation incl. KILL after cached exit (B4); host must still exclude foreign reapers/reaping; PID-reuse race narrowed not eliminated. |
| 4 | RESOLVED | DispatchId/CustodyId/report/trait surface, panic recovery, explicit abandonment, mock/real parity (B1/B3/B5). |
| 5 | RESOLVED in library | Registry lifetime independent of facade, explicit state machine, shutdown Outstanding for Failed/OwnershipLost, atomic closure, recorded abandonment; hosts must call shutdown before abrupt exit. |
| 6 | RESOLVED | Structured PID-free `CleanupFailure` + accurate exit-known/live-members/attempts; `CustodyReport`; tests assert. |
| 7 | RESOLVED | StreamCaptureReport + host ExecResultSummary.stream + lower-bound wording; Complete only on clean EOF. |
| 8 | RESOLVED for registered path | Deposit quarantine/inert transfer failure/abandon; no hidden Drop or untracked thread; post-fork reservation preserved; unregistered path keeps SE2a.1 backstop. |
| 9 | DONE (retained) | `CustodyOutcome::Settled`. |
| 10 | DONE (retained + extended) | Deterministic final-drain panic hook retained; registered supervisor/reclaimer panic seams/tests added. |
| 11 | PARTIAL / remainder deferred | Linux `/proc` enumeration now fails closed except ENOENT/ESRCH disappearance; macOS fallback overcount and pidfd identity pinning remain deferred host/reliability debt. |
