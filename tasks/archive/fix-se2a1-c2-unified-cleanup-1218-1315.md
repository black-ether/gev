# SE2a.1-C2 — Unified Cleanup Ownership

- Agent: Ether
- Started: 2026-12-18 13:15 +0800
- Completed: 2026-12-18 13:52 +0800 — implementation complete, awaiting independent evaluation.
- Branch: `se2a1-c2-unified-cleanup`, base `b64a82022ed780dfd2677b91f11bac14e9be64ba` (C1 docs tail; C1 evaluated implementation `0fd7fe731aaff0b801ae7e7e80ecbf4d3df4ffa7`).
- Commits: `f82968b` (unified cleanup + terminology + tests), `0b3b850` (final-drain test timing robustness). Implementation candidate: `0b3b850d42211b20ec9cf868eff99458293551bc`.

## Report

**Outcome: done — awaiting independent evaluation.**

**§1 Unified cleanup ownership.** The C1 exceptional paths ran a *separate* termination algorithm (`emergency_reclaim`/`poll_reap`/`custody_reclaim`) that violated the ownership invariant twice: an already-exited leader was reaped immediately and the function returned, abandoning living descendants; and the custody thread reaped the leader as soon as it died, before group cleanup was confirmed. All three functions are deleted. `cleanup_owned` became `cleanup_owned_with_budget(owned, exit, output, budget) -> (CleanupStatus, finished)`: the single sequence — observe leader without reaping → establish group state → TERM → grace → KILL → confirm → reap leader last — now serves ordinary cleanup, the unwind emergency path, the Drop guard, and the reclamation thread. The Drop guard runs it under a 750 ms budget (`DROP_CLEANUP_BUDGET`); an unfinished sequence transfers the **still-unreaped** leader to the reclamation thread, which runs the same full sequence.

**§2 Ownership-loss ruling applied.** Hana's recommendation to continue signaling after `ECHILD` was **not** adopted, per Jojo's ruling. If the leader cannot be observed as our unreaped child (initial observation, or mid-sequence), the sequence stops signaling immediately, records `ownership_lost` on the owner, and reports `Failed`. This applies identically in ordinary, emergency, Drop and transferred cleanup. Host `SIGCHLD` disposition and foreign-reaper exclusion remain explicit integration obligations (documented, unchanged).

**§3 Exceptional custody, honestly described.** The reclamation thread is documented in code as *best-effort*, not guaranteed custody. **Contract mismatch (reported, not changed):** the accepted executor contract cannot transfer an unresolved owned process to the caller — `ExecResult`/`CleanupStatus` can only report failure; guaranteed custody would require a contract change (e.g. an unresolved-process handle adopted by a Session-level custodian). Within the current contract, `OwnedProcess::drop_custody` returns an explicit `CustodyOutcome` (`Finished` / `Transferred` / `Unresolved`); on transfer failure it makes one final ownership-checked KILL and deliberately leaves the leader unreaped rather than silently discarding it. A destructor has no reporting channel, so the outcomes are surfaced through the factored `drop_custody` API, tests, and this record.

**§4 Handshake terminology (no classification change).** Verified in `exec_child`: the error-reporting pipe is separate from the merged output pipe; its write end is a standalone descriptor, never dup2'd onto stderr (the output pipe is what is dup2'd onto stdout/stderr). The C1 comments claiming otherwise — and claiming zero record bytes "prove execve succeeded" — are corrected in `resolve_handshake_after_exit`: zero drained bytes after leader exit establish that **no failure record was delivered**; the exit classifies naturally. The unit test is renamed `leader_exit_with_no_record_delivered_classifies_naturally`, and an erratum correcting the claim was appended to the archived C1 record.

**§5 Regression evidence (production mechanism, not replicas).** Five lib unit tests drive `drop_custody`/`custody_thread_main` against real forked process groups (leader + descendant, readiness-synchronized): (a) exited leader + living TERM-ignoring descendant → bounded attempt transfers with leader unreaped; thread terminates descendant and reaps leader (test-side waitpid gets ECHILD); (b) leader dies on TERM before descendant → transferred KILL escalation completes; (c) TERM-responsive group → `Finished` inside Drop budget, leader reaped; (d) foreign reap (test kills+reaps the leader) → `ownership_lost`, descendant provably still alive 300 ms later — no signal attempted; (e) fault-injected spawner failure → `Unresolved`, final KILL terminates descendant, leader left as an unreaped zombie the test then reaps itself. Plus the integration test `panicking_consumer_in_final_drain_keeps_custody` (escaped pipe-holder delivers the marker into the post-cleanup drain region; panic propagates, leader reaped by the library, fd/thread baselines restored). The existing collection/cleanup panic integration tests pass unchanged.

Two test-fixture defects found and fixed during verification (both mine, both recorded here): the fixture descendant's readiness byte could interleave into the leader's 4-byte pid report on the same pipe, corrupting the parsed descendant pid (one observed full-suite flake of the ownership-loss test; fixed with a separate readiness pipe — after the fix, repeated combined lib+reclamation rounds are green); and the final-drain test's single +50 ms marker missed the drain window on macOS CI (fixed by repeated markers + a 150 ms leader linger).

**Verification (measured, Linux VM, Rust 1.100.0, warm cache).**
- Targeted: lib 379, se2a1_unix 17, se2a1_unix_probes 5, se2a1_unix_reclamation 5 — exit 0.
- Full AI regression once after consolidation: `cargo test --manifest-path ai/Cargo.toml --no-fail-fast` — exit 0, 490 passed + 1 ignored (C1 baseline 484 + 5 custody unit tests + 1 final-drain test).
- Stress: repeated lib + reclamation rounds green after the fixture fix (one pre-fix flake, root-caused above).
- Targeted CI: run 50232957067 at `f82968b` — Ubuntu success, both macOS jobs failed only on the final-drain timing defect (fixed in `0b3b850`); run 50233522985 at `0b3b850` — **3/3 success**.
- Full CI: run 50233932757 dispatched once with `scope=full` at `0b3b850` — **12/12 success on attempt 1**.

**Remaining limitations.** Ownership establishment uses `waitid` on the pid: if a foreign reaper reaps the leader *and* the pid is recycled by the same parent before cleanup observes it, observation can alias the recycled process (a pidfd held from fork would pin identity; adopting pidfd is a separate design step, not taken here). The custody transfer remains best-effort per §3. macOS behaviour of the new unit tests is covered by CI (they run in the lib target under the unix-dev lane). Hana's evaluation file itself was not present in this environment (see the note under the header); this correction implements the assignment's §§1–5 rulings, and anything in the full evaluation beyond them remains for the independent evaluator to re-check.

Note on sources: the assignment references `SE2A1-C1-E1-HANA.md` as supplied alongside; the file was not present anywhere in this environment (searched the workspace and the full filesystem). The correction proceeds on the assignment's own rulings (§§1–5), which are self-contained; anything in Hana's full text beyond those rulings is not covered and is flagged for Jojo.

## Original prompt (condensed assignment, SE2a.1-C2)

C1-E1 verdict NOT-YET. B1 descriptor isolation is closed; the original B2 callback-panic reproduction is closed; timeout overflow and handshake validation are accepted — do not reopen them. Correct the exceptional cleanup mechanisms introduced by C1, preferring consolidation of existing cleanup logic over another independent termination algorithm:

1. Preserve the ownership invariant in emergency/transferred paths: observe leader without reaping → establish group state → signal members → escalate → confirm → reap leader last. Never transfer a group after prematurely reaping its leader.
2. Ownership-loss ruling: do NOT adopt Hana's recommendation to continue signaling after ECHILD. Once ownership is lost or cannot be established, stop signaling that identity and report unresolved cleanup honestly — consistently across ordinary, emergency and transferred cleanup. Host SIGCHLD disposition / foreign-reaper exclusion remain explicit integration obligations.
3. Exceptional custody: bounded Drop; no unconditional blocking wait in Drop; a detached best-effort thread must not be described as guaranteed custody; handle transfer failure honestly; if stronger custody needs a Session/executor contract change, report the precise mismatch before changing the contract.
4. Handshake terminology: no classification change. Correct the false claim that the handshake write end is duplicated onto stderr (error pipe and merged output pipe are separate). Zero drained bytes after leader exit establish that no failure record was delivered, not that execve succeeded. Fix comments, terminology, the unit-test name, and the archived C1 task record.
5. Targeted regression evidence against the actual production cleanup mechanism (private unit tests / test-only instrumentation): emergency cleanup with exited leader + living TERM-ignoring descendant; leader terminating on TERM before descendant; transferred cleanup with leader-first termination; ownership loss (no subsequent signal attempted); panic during collection and cleanup still handled; final-drain panic; exceptional transfer and transfer failure via controlled fault injection. Assert actual descendant termination and leader reclamation. No real kernel uninterruptible sleep required.
- Verification: warm Linux caches; focused corrective tests + the three SE2a.1 integration targets; affected AI regressions once after consolidation; targeted Unix CI during correction; full CI once on the final candidate.
- Constraints: no new crates, no spawn replacement, no Session/collector redesign without a contract-mismatch report, no SE2a.2/SE2a.3/Windows, no unrelated refactoring. Preserve the complete correction history. Stop awaiting independent evaluation.

## Requirements checklist

- [x] Unified cleanup sequence reused by ordinary/emergency/Drop/transferred paths; leader reaped last everywhere
- [x] Ownership loss (ECHILD) stops all signaling in every path; honest Failed reporting
- [x] Bounded Drop with budget; honest best-effort transfer; transfer failure handled and reported; contract mismatch stated
- [x] Handshake terminology corrected in code comments, unit-test name, archived C1 record
- [x] §5 unit/integration regression cases against the production mechanism
- [x] Targeted tests + AI regressions once; targeted CI; full CI once on final candidate

## Acceptance and consolidation (2026-12-18)

- **Hana SE2a.1-C2-E2 verdict: ACCEPT SE2a.1** at evaluated implementation `0b3b850d42211b20ec9cf868eff99458293551bc` (relayed by Jojo, 2026-12-18 15:08 +0800). Acceptance covers the Unix supervision foundation only.
- CI evidence at the evaluated revision: targeted CI run 50233522985 (`scope=unix-dev`) 3/3 success; full CI run 50233932757 (`scope=full`) 12/12 success on attempt 1.
- Consolidated into `shell-execution` by merge commit `47b36b0` (no squash; C1+C2 corrective history preserved). Post-merge verification: `git diff 0b3b850..HEAD -- ai/` is empty — the production tree is byte-identical to the accepted implementation, so no redundant CI was run.
- Integration obligations arising from SE2a.1 are recorded separately in `tasks/archive/docs-se2a-integration-obligations-1218-1508.md`. None were implemented during consolidation.
