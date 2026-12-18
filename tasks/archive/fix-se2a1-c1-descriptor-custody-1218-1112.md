# SE2a.1-C1 — Descriptor Isolation and Unwind Custody

- Agent: Ether
- Started: 2026-12-18 11:12:21 +0800
- Completed: 2026-12-18 12:12 +0800 — implementation complete, awaiting Hana's independent evaluation (SE2a.1 remains open).
- Branch: `se2a1-c1-descriptor-custody`, base `00997d2106824790944ec7fc305e98e30d2524e6` (DEV-OPT-1 consolidation; production baseline unchanged from evaluated `aba5c8e4f3ac9afaa24ab44d0a6ed2b6b98d8c93`, docs tail `2c8a93c`).
- Commits: `3c8fde8` (implementation + tests + this record), `2dc720e` (environment-proof descriptor-isolation regression test), `0fd7fe7` (fdlist helper macOS cfg fix). Implementation candidate: `0fd7fe731aaff0b801ae7e7e80ecbf4d3df4ffa7`.

## Report

**Baseline reproduction (at `00997d2`, production = `aba5c8e`).** The evaluators' probes reproduced both blockers before any fix: B2 — panicking consumer left owned leader pid 11068 alive after the unwind; B1 — 2/720 concurrent executions showed descriptor/classification anomalies; blocking consumer measured 3.003 s against a 200 ms timeout (documented consumer contract, not a code defect).

**B1 — descriptor isolation (`ai/src/exec/unix.rs`).**
- Linux/Android: `pipe2(O_CLOEXEC)` at creation and `F_DUPFD_CLOEXEC` in `lift_fd` — no non-atomic window remains. Nonblocking mode is still applied only to supervisor read ends; a new unit test (`pipe_ends_are_cloexec_and_only_read_ends_nonblocking`) pins CLOEXEC on all ends, O_NONBLOCK on read ends only, and blocking child write ends.
- macOS (no pipe2): `SPAWN_SERIAL` mutex held by the parent from pipe creation through fork and the parent's closing of the child ends. It is never acquired in the child (`exec_child` does not touch it). Module docs state the residual explicitly: this covers `execute_process` callers only — unrelated host forks/descriptors are NOT isolated, and host enablement requires resolving or accepting that window.
- Handshake resolution after leader exit no longer waits for pipe EOF. Root cause found during correction: the handshake write end is dup2'd onto the child's stderr, so EOF waits for every stderr-inheriting descendant, and under concurrency also for sibling children caught between fork and execve (a 25 ms bounded-EOF poll was measured insufficient under load). The leader's exit is the completion proof: a failure record is one atomic 8-byte write strictly before exit, so zero drained record bytes at leader exit proves execve succeeded; a partial record stays Uncertain. The old unit test encoding EOF semantics was replaced by `leader_exit_with_no_record_bytes_proves_spawn_succeeded` and `leader_exit_with_partial_record_is_uncertain`.

**B2 — unwind custody.**
- Supervision (loop, cleanup, final drain) runs under `catch_unwind`. On panic, emergency cleanup runs the full `cleanup_owned` with a discarding sink — the panicking consumer is never re-invoked — and the original panic resumes (no fabricated result).
- `OwnedProcess` tracks `reaped` (set in `cleanup_owned` after a successful reap) and gains a Drop guard: if dropped unreaped it runs a bounded, non-blocking reclamation (ownership is proven via `waitid` first — `ECHILD` means ownership lost and nothing is signaled), then explicitly transfers custody to a `gev-exec-custody` reclamation thread (TERM → grace → KILL → reap) if reclamation is still unconfirmed. No unconditional blocking waitpid in the destructor; the identity is never signaled after reaping.
- Tests (`ai/tests/se2a1_unix_reclamation.rs`, serialized): panic during collection and panic during cleanup-phase drain (TERM-ignoring descendant printing only during grace) — both verify leader + descendant termination, leader reaped by the library (test-side waitpid gets ECHILD, not a zombie), and descriptor/thread counts returning to baseline. A concurrent-batch reclamation test covers post-concurrency counts.

**Small corrections.** Overflowing timeouts are rejected pre-spawn as `SpawnFailed` (previously `checked_add` overflow silently disabled the deadline); a test asserts rejection and that nothing starts. Complete handshake records are validated (known stage, plausible errno) before `SpawnFailed` classification — invalid records are Malformed/Uncertain (unit-tested). The bounded/nonblocking consumer requirement is documented on `execute_process` and in the module docs, without claiming arbitrary callbacks respect the deadline.

**Regression-test environment failure (CI run 50216867867, all 3 unix-dev jobs).** The first version of the concurrency test asserted the child's descriptor set equals exactly {0,1,2,3}; CI children showed additional high-numbered descriptors (131–146) — pre-existing host descriptors inherited from the runner/harness process (created without CLOEXEC before the test started), i.e. the documented residual category, not executor descriptors. The test now snapshots the host descriptor set and enumerates the child's set with a compiled opendir-based helper: anything beyond stdio + host set is an executor leak. Sensitivity verified by temporarily reverting to non-atomic pipe creation: the test fails at iteration 0 ("executor descriptor 12 leaked into child"); with the fix it passes. A macOS-only helper compile error (duplicate `Dirent`, missing cfg on the Linux layout) was fixed in `0fd7fe7`.

**Verification (measured, Linux VM, Rust 1.100.0, persistent target cache).**
- Targeted: `cargo test --manifest-path ai/Cargo.toml --lib --test se2a1_unix --test se2a1_unix_probes --test se2a1_unix_reclamation` — exit 0; lib 374, se2a1_unix 17, probes 5, reclamation 4.
- Stress: se2a1_unix + reclamation suites 5 consecutive rounds green (one early thread-count flake in the new concurrency reclamation test was a harness-thread teardown artifact; the assertion now polls for baseline return within 2 s, 6/6 rounds green after).
- Full AI regression once on the consolidated correction: `cargo test --manifest-path ai/Cargo.toml --no-fail-fast` — exit 0, 484 passed + 1 ignored across all targets.
- Clippy on this VM reports one error in pre-existing `poll_readable` ("loop never actually loops", untouched by this slice) plus pre-existing warnings; the repo is not rustfmt-clean at baseline (569 diffs) and CI has no fmt/clippy gate.
- Targeted CI: run 50216867867 (at `3c8fde8`) failed on the environment-sensitive test above; run 50217875528 (at `2dc720e`) Ubuntu success, macOS failed on the helper cfg; run 50218298249 (at `0fd7fe7`) **3/3 success** (ubuntu-latest, macos-15, macos-15-intel).
- Full CI: run 50218695020 dispatched once with `scope=full` at `0fd7fe7`. Attempt 1: 11/12 — the only failure was `daemon_refuses_concurrent_asks_and_cancels_on_client_exit` (cli package, `cli/tests/cli_pipes.rs`) on macos-15, failing at daemon startup ("Invalid argument (os error 22)") plus a timeout unwrap; that package and test are untouched by and independent of this slice (the exec module is unwired), and the same test passed on the other three platforms in the same run. Rerunning the failed job (attempt 2) passed: **12/12 success at `0fd7fe7`**.

**Remaining uncertainties.** macOS mutex serialization is verified by CI test passage, not by a dedicated adversarial probe on macOS hardware; the custody-thread transfer path is exercised only if bounded Drop reclamation fails (not forced in tests); host SIGCHLD disposition / foreign reaper behaviour (evaluation U1/U2) remains as documented in the forensic evaluations. SE2a.1 remains awaiting Hana's independent evaluation of this correction.

## Original prompt (condensed assignment, SE2a.1-C1)

Correct the two demonstrated SE2a.1 blockers from the Ether and Hana forensic evaluations, retaining the raw fork/execve supervisor (no std::process::Command replacement):

- B1 descriptor isolation: atomic CLOEXEC creation on Linux (pipe2, F_DUPFD_CLOEXEC), nonblocking only on supervisor read ends, macOS serialisation of descriptor creation/fork without ever acquiring the parent mutex in the child; document the residual host-wide window; concurrent regression coverage (clean-exit classification, no foreign descriptors, no output contamination, cleanup/reclamation, blocking child output preserved).
- B2 unwind custody: a panicking output consumer must not abandon the owned process/group; cleanup must not re-invoke the panicking consumer; never signal after reaping/ownership loss; no unconditional blocking waitpid in a destructor; unconfirmed reclamation is retained or explicitly transferred; honest outcomes. Test panic during normal collection and during cleanup/final drain; verify leader + descendant termination, reaping, descriptor reclamation.
- Small corrections: reject invalid/overflowing timeouts instead of silently disabling the deadline; validate complete handshake records before classifying SpawnFailed; document the bounded/nonblocking consumer requirement.
- Incorporate DEV-OPT-1 (`00997d2`): use targeted CI (`gh workflow run test.yml --ref <branch> -f scope=unix-dev`) during correction; dispatch `scope=full` once on the final acceptance candidate.
- Constraints: no Session/collector/redaction redesign, no new crates, no SE2a.2/SE2a.3, no Windows executor, no host enablement. SE2a.1 remains awaiting Hana's independent evaluation after this correction.

## Requirements checklist

- [x] Reproduce B1/B2 at the pinned baseline with the independent probes
- [x] B1 Linux atomic CLOEXEC + F_DUPFD_CLOEXEC; macOS creation/fork serialisation; residual window documented
- [x] B1 concurrent regression coverage in the unix-dev CI targets
- [x] B2 unwind custody guard; panic tests (normal + cleanup/final-drain); termination/reaping/fd verification
- [x] Timeout overflow rejection; handshake record validation; consumer-requirement documentation
- [x] Targeted Unix tests + repeated concurrency stress, persistent cache
- [x] Affected AI regressions once on the consolidated correction
- [x] Targeted CI (scope=unix-dev); scope=full once on the final candidate

## Erratum (SE2a.1-C2, 2026-12-18)

The B1 paragraph above contains a false mechanism claim, corrected here and in the code (the classification behaviour is unchanged):

- The handshake (error-reporting) pipe is **separate** from the merged output pipe. Its write end is held by the pre-exec child as a standalone descriptor; it is **not** dup2'd onto the child's stderr (the *output* pipe is what is dup2'd onto stdout/stderr), and descendants of the leader never hold it. EOF on the handshake pipe can be delayed by sibling children of the supervisor process caught between fork and execve holding an inherited copy — not by stderr-inheriting descendants.
- Zero drained record bytes after leader exit establish that **no failure record was delivered**, not that "execve succeeded". The exit is classified naturally because no failure was reported through the only pre-exec failure channel.
- The unit test named in that paragraph was renamed in C2 to `leader_exit_with_no_record_delivered_classifies_naturally`.

C1-E1 also found the C1 exceptional cleanup paths (Drop guard / custody thread) violated the leader-reaped-last ownership invariant; that correction is SE2a.1-C2 (`tasks/current/fix-se2a1-c2-unified-cleanup-1218-1315.md` at the time of writing).
