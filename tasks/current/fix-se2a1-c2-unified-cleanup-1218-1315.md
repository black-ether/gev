# SE2a.1-C2 — Unified Cleanup Ownership

- Agent: Ether
- Started: 2026-12-18 13:15 +0800
- Completed: (pending)
- Branch: `se2a1-c2-unified-cleanup`, base `b64a82022ed780dfd2677b91f11bac14e9be64ba` (C1 docs tail; C1 evaluated implementation `0fd7fe731aaff0b801ae7e7e80ecbf4d3df4ffa7`).

## Report

(pending — filled at completion)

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

- [ ] Unified cleanup sequence reused by ordinary/emergency/Drop/transferred paths; leader reaped last everywhere
- [ ] Ownership loss (ECHILD) stops all signaling in every path; honest Failed reporting
- [ ] Bounded Drop with budget; honest best-effort transfer; transfer failure handled and reported; contract mismatch stated
- [ ] Handshake terminology corrected in code comments, unit-test name, archived C1 record
- [ ] §5 unit/integration regression cases against the production mechanism
- [ ] Targeted tests + AI regressions once; targeted CI; full CI once on final candidate
