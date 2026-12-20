# SE2b.1b-E1 — Native Windows process supervision

**Not yet. Hold consolidation and SE2b.1c.** The real launch sequence and ordinary process-tree cleanup worked. Prelaunch exits leak handles, emergency cleanup runs inside a destructor, and several failure paths lose ownership or overstate the evidence. The Windows tests also interfere under normal parallel execution. Correct the Windows adapter and tests before making the reader depend on them. The evidence does not call for redesigning shared custody.

| Evaluation | Value |
|---|---|
| Evaluator | Codex |
| Started | 2026-12-20 17:06:02 +08:00 |
| Completed | 2026-12-20 17:18:16 +08:00 |
| Branch | `feat/se2b1b-windows-process-supervision` |
| Evaluated | `5dcec3b2755f68b5213d1aacbe39a4e30086f7ec` |
| Direct parent | `9f5356da324f454ef80ccf911dd4cd2056f07713` |
| Accepted foundation | `d9fe1727c76ce0f04e51d82db61814909f89ddd5` |
| Host | Windows 10.0.26300, x86_64-pc-windows-msvc, Rust 1.100.0 |

[Probe results](SE2B1B-E1-probes/results.txt) · [Runner](SE2B1B-E1-probes/run.py) · [Checks](SE2B1B-E1-probes/checks.rs) · [Helper](SE2B1B-E1-probes/fixture.rs)

## Blocking findings

Line numbers refer to `ai/src/exec/windows.rs` at the evaluated revision. Names in backticks identify reproducible probes.

### B1. Prelaunch returns orphan both child standard handles

`execute_process` owns `spec.stdio` at entry. The deadline, validation, cancellation, expiry and reservation returns at 2397–2480 bypass explicit disposal. Job creation failure at 2493–2504 rolls back only the reservation. The inert owners at 441–530 and 632–683 cannot close either endpoint. `pre_spawn_run` always returns `Complete` without custody (1769–1792). Before arming at 2582, explicit closes on some branches also leave no general unwind guard.

**Native reproduction.** In `early`, already cancelled, zero timeout, deadline overflow, relative application, relative cwd, malformed command line, malformed environment and closed registry each gave **zero close attempts, two open handles, no registry entry and complete cleanup**. The parent could still peek the output pipe, independently demonstrating a live writer. With a missing executable, real creation instead failed with error 2, closed all three setup handles and left a broken pipe. Job creation failure was inspected, not injected.

Own disposable setup from function entry through all returns and unwinds, transferring it once when arming. Preserve inert behavior for unresolved jobs and processes. Require broken-pipe evidence and exact close accounting on each no-spawn branch.

### B2. Confirmed-acquisition unwind can abort before deposit

At 1250–1271, `AcquisitionGuard::drop` takes the only lease and calls bounded cleanup directly. It can terminate, wait and query while Rust is already unwinding. The outer catch at 2632 starts after acquisition. A second panic escapes the destructor before either settlement or deposit.

* `panic_unresolved` used the existing confirmed-success panic and a persistent query error. The original panic survived, the exact suspended process signalled, and the process and job stayed in `Failed` quarantine until recorded abandonment. One termination, no hidden retry.
* `double_panic` replaced the query error with a **scratch-only panic**. The isolated test process exited **3221226505 (0xC0000409)** twice. The stack runs from acquisition through guard Drop, cleanup and accounting. The watchdog owned the otherwise unassigned child. This demonstrates an unwind-safety failure under injection. There is no ordinary production callback between success recording and publication.
* After publication, `published_panic` forced both normal and emergency accounting to panic. The surviving outer `PublishedProcess` deposited both handles as `Failed`. The unprotected second call at 2638 can replace the original panic payload.

Keep the owner outside protected cleanup, preserve the original panic, and deposit actual residual ownership if emergency work fails. A destructor may deposit or dispose proven-idle setup. It must not start termination or waiting.

### B3. Failed or interrupted close can erase the last owner

At 513–527, 798–843 and 881–909, the adapter removes handles before close succeeds. Temporary failure sets a sticky flag but loses the handle. Terminal disposal ignores errors. The core catches terminal-hook panics with the borrowed lease still present (`custody.rs` 624–667), but cannot restore a field already taken.

* `close_error` used native close protection. A protected supplied stdout writer stayed open after unresolved cleanup and explicit abandonment. A protected job stayed open despite `Complete` and `Reclaimed`. The job test deliberately modified a private handle to force failure, outside ordinary trust assumptions.
* `terminal_panic` injected a panic immediately before native close in the borrowed release hook. The exact process handle remained open and was absent from the lease. The job was still present. This directly checks the lease the core would retain. It does not simulate a spontaneous Win32 exception.

Keep unclosed resources accountable through error and unwind. Distinguish proven identity loss from a rejected close. Do not blindly retry a possibly stale number. Preserve positive process proof independently so residual disposal never repeats termination.

### B4. Unassigned leader evidence is mishandled

* **Live count.** At 2071–2080 a job count becomes the entire live count. In `reduced_rights`, a real suspended, unassigned process was observed through a duplicate without termination rights. Windows returned access denied. The full-rights witness remained unsignalled and the job empty. Cleanup correctly stayed unresolved but reported `Some(0)`. `no_kill` reproduced this through the failed-assignment result path. Report unknown when the count omits an unconfirmed leader.
* **Missing exit code.** At 1913–1926 and 1963–1992 a retrieval error is recorded, then discarded by the success branch. The second reduced-rights duplicate allowed wait and termination but lacked query rights. Windows returned error 5, the leader signalled, and cleanup returned `Reclaimed` with no code. `no_code` reproduced `SpawnFailed` plus `Complete` on the assignment-failure path. Preserve the signal fact, require the reviewed uncontained-process code evidence and retain unresolved custody without changing the winning reason.
* **Independent valid identity.** In `lost`, cancellation immediately after creation plus simulated invalid job identity broke out at 1951–1954 before exact-process termination at 2015–2034. No resume, no job or process kill, truthful `OwnershipLost`, but the suspended leader remained alive even after explicit abandonment. The probe terminated it through a retained exact handle. A never-assigned child has no kill-on-close protection. Use the independently valid process during the original cleanup before quarantining loss. Do not add a retry to abandonment.

The reduced-rights fixtures deliberately changed access on duplicates. Ordinary successful creation supplies stronger handles. Invalid identity was a deterministic seam, with the simulated lost job left open for test teardown. No destructive stale-slot experiment was needed.

### B5. Custody observation and attempt totals can assert false facts

`WindowsLease::observe` (912–951) treats an empty, unproved lease as reclaimed. In `empty`, backend attempt correctly returned `Quarantined`, observation returned `Reclaimed` with exit unknown, and synthetic post-acquisition settlement published **exit known, zero members, Reclaimed**. This is a backend contract counterexample. I found no real successful spawn that constructs this empty state. Also guard the missing-lease fallback at 1397–1400 against post-create rollback. Require explicit positive proof for observation.

The Windows entry points never call `begin_cleanup_attempt` (`custody.rs` 1264–1273, contract in `exec/mod.rs` 765–772). All five tree runs, the confirmed-success emergency attempt and inline loss reported **zero** cumulative attempts. `reclaim` reported **one** after inline cleanup and a reclaimer pass. Publish `Cleaning` and count each real inline or emergency attempt once. Keep direct abandonment and cached observation free of extra attempts.

### B6. Default parallel Windows regressions are unreliable

Two unchanged Windows-suite runs failed **12/33** and **15/33**. In the second run the panic test missed its armed panic and the exit-code test received that exact panic. Other tests consumed query errors or checked membership in another test's job. The process-wide capture slot, barriers, counters and fault switches at 137–420 are reset or consumed by unrelated tests (3687–3694). Isolate across test, supervisor and reclaimer threads or serialize the interacting fixtures internally. Verify the ordinary runner as well as serial execution. No CI change is needed.

## What the implementation establishes

**Acquisition and setup.** The caller supplies a durable registry. Reservation ensures reclaimer availability, capacity and dispatch lookup before creation (1005–1022, 2470). The initialized job and child ends enter the lease with a zeroed output slot (1087–1105). The armed guard marks the attempt before invoking the raw `CreateProcessW(...) != 0` closure (1309–1348, 2582–2606). On success the first operations copy the process and thread into the lease and record confirmed success before any hook. On failure the first native call saves `GetLastError`, undefined outputs are ignored and known setup rolls back. Unknown acquisition retains a failed dispatch without adopting outputs. The accepted foundation's success boundary holds.

The attribute list checks sizing, uses word-aligned stable storage and a separate stable two-handle vector, tracks initialization and deletes only an initialized list once (1499–1581). Launch uses absolute application and cwd, mutable UTF-16 command line, explicit Unicode environment and sized extended startup info. Inheritance is enabled for exactly the two distinct listed ends, with common stdout/stderr. The test caller closes the stdin writer. Parent child-end copies close before assignment on the normal path. B1 and B3 qualify the failure paths.

**Assignment and terminal precedence.** The private job is unnamed and non-inheritable with kill-on-close alone (1583–1610). Process and thread security attributes are null. Suspended launch has no breakaway or unrestricted fallback. At 2176–2354 assignment is independent of resume. Only confirmation permits a single resume. Ambiguous entry precedes the syscall. Return 1 releases, 0 and 2 through DWORD_MAX−1 are uncertain, and DWORD_MAX captures the immediate error and conservatively returns uncertain. No ambiguous result claims proven non-execution.

The absolute monotonic deadline precedes internal preparation. Cancellation precedes expiry before launch, after creation, after assignment and at the last decision. The last check is followed by handle selection and infallible state publication in production. Cancellation after that observation can still race the syscall. The barrier probe confirmed cancellation over simultaneous expiry and expiry alone, both without resume. External termination before release produced native resume return 0 and `Uncertain`. After release, exact process signalling wins over cancellation then expiry (2084–2165). Exit codes are read only after signal. The selected cause is frozen before cleanup.

**Process proof and custody.** The main loop checks the exact leader, then freshly queries private job accounting. It requires signal and zero in the same pass and excludes outstanding assignment and recorded loss. Actual membership resolved both unknown-assignment fixtures, one assigned and one unassigned, without resume. A nonzero count prevents success. A transient query error still allows job termination. No supervisor-held additional member handles exist in 1b. I found no production PID retargeting, ambient job termination or known-lost handle close. A cached retry in `proof` consumed neither an armed query fault nor another termination. B3–B5 qualify partial proof, lost identity and reporting.

Normal settlement transfers unresolved leases to the existing reclaimer. In `reclaim` a withheld query preserved `Exited(31)` with failed cleanup and custody. Clearing it yielded positive reclamation without subsequent termination. Confirmed-acquisition unwind and published-owner Drop differ as described in B2. Failed and lost quarantine go directly through recorded abandonment before disposal. An active pending lease can receive the existing authorized final attempt (`custody.rs` 1005–1093, 2075–2188). Windows disposal itself performs no extra cleanup attempt. I found no automatic abandonment. The outer core's protected hooks remain intact.

## Independent native evidence

Each tree used a fresh directory and readiness files. The child joined a nested job before creating its own child. Before each trigger, all three retained processes were live, each belonged to the supervised job, and accounting read three. A duplicate job handle permitted a fresh independent query after supervisor return. The signals below are zero-time observations immediately after receiving the result, in leader, child, grandchild order. Every run made one job termination call and all three handles eventually signalled within the separate bounded waits.

| Trigger | Ready | Total | Winner | Active at return | Signals at return |
|---|---:|---:|---|---:|---|
| Natural exit | 49 ms | 55 ms | Exited(27) | 0 | yes / no / no |
| Cancellation | 34 ms | 49 ms | Cancelled | 0 | yes / yes / yes |
| 1.5 s deadline | 34 ms | 1,517 ms | TimedOut | 0 | yes / yes / no |
| External leader termination | 35 ms | 36 ms | Exited(71) | 0 | yes / no / no |
| Natural exit with first query fault | 31 ms | 34 ms | Exited(27) | 0 | yes / no / no |

**Zero active members proves owned-job emptiness only.** The independent witnesses directly show why universal descendant signalling cannot be inferred.

* **Actual native assignment failure.** `quota` filled a one-process private job with a separately controlled ready helper. The armed acquisition API created another suspended target outside that job. A duplicate confirmed it was live and unassigned. The real supervisor made one native assignment call, received 1816, made zero resume calls, reported `SpawnFailed`, and settled the signalled target and empty job. The marker was absent and the positive control wrote it. This tests the real assignment path with a specially prepared job, outside the default job factory configuration.
* **Restrictive parent.** `restrictive` occupied the launcher's parent quota. Real `CreateProcessW` failed with 1816 before either assignment or resume. This is a separate failure boundary.
* **Codes and inheritance.** 259 returned as an exit code and 0xC1234567 retained its bits as −1054653081. The helper could not signal an unlisted inheritable event. Listing the same event in a control launch signalled the parent observer. Real stdin EOF and distinct merged stdout and stderr writes were observed.

## Verification and scope

I applied SE0 A7/A9, the implementation specification §§1.1–1.5, 1.9–1.10 and slice boundaries, and the reviewed P1–P4 and H1 amendments over conflicting Pi §§4–5 recommendations. I checked the implementation closeout, armed-acquisition correction and backend-hook panic-safety records against the code.

The implementation changes only the Windows module, AI manifest and task record. The custody blob is unchanged at `6894e0e8dc1bb02f59a58378cb8339d539e25539`. The pinned Windows-only `windows-sys =0.61.2` adds only JobObjects for containment and Pipes for test-only anonymous `CreatePipe` use. Both are justified. Pipes is enabled on Windows builds generally although only tests use it. No lockfile change. Closeout `79e4c554b9157a8c12c67126cb4d54d7fd7152db` changes only the archived task record. Its AI tree matches the implementation exactly.

I reviewed all 19 additions including the isolated parent helper. Their serial coverage includes creation, tree cleanup, control gates, ambiguity, inheritance, termination and recovery. The assignment test forces failure, the restrictive test accepts generic spawn failure, and the normal tree test discards its return-time signal sample. Cancellation and timeout use just the leader. The original event check lacks a successful child-side control, and reopening an already disposed panic target by PID is optional. The independent probes strengthen those checks.

Serial locked offline reruns passed **33/33 Windows**, **20/20 neutral custody**, **435/435 AI library** and **44/44 SE1 shell**. These overlap. The sandbox initially denied the shell fixture directory. The approved rerun passed. B6 records the default parallel failures.

To reproduce from the repository root on native x64 Windows with cached Cargo dependencies, Rust and Python 3.14, run

```powershell
python tasks/archive/SE2B1B-E1-probes/run.py 5dcec3b2755f68b5213d1aacbe39a4e30086f7ec --parallel
```

The runner exports the revision under `target`, builds in isolation, and runs each probe in a fresh suspended test host assigned to a separate watchdog job before release. The watchdog bounds each process and contains helpers even if the test aborts. The final five probes add explicit error or panic seams only in the scratch copy. Successful observation tests can expose a defect. Inspect the recorded values and per-process exit codes. The archived excerpts combine the initial run and focused reruns. A preliminary shared-target build selected zero probes and was discarded. The runner now verifies test discovery.

**Non-blocking limits.** A signalled leader makes the timed wait at 2045 return immediately, so persistent accounting failure can busy-poll until the 500 ms cutoff. Pace that branch before integration. The 10 ms slice and settlement cutoff are policy bounds. No hard scheduler guarantee is implied. External thread interference, private-handle tampering, broker escape and host death before assignment remain outside the ordinary proof. Reverse inheritance still requires the host gate.

No production changes, CI dispatch, merge or mixed resource-stability run. Reader ownership, combined supervision, full residual integration and SE2b-R1 terminal-retention accounting remain later work. Re-evaluate B1–B6 on the corrective revision before consolidation or starting SE2b.1c.
