# debug — SE2-H2-R1 hidden console cleanup regression

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21T22:27:39+08:00 (2026-12-21T14:27:39Z)
- Completed: 2026-12-21T22:31:56+08:00 (2026-12-21T14:31:56Z)
- Repository: `C:\Users\ncode\scripts\gev`
- Branch: `feat/se2-host-safety`
- Baseline / restored revision: `9da5c5e813e5219b0db90287efa4d65b200c9c82`
- Native environment: Windows build `10.0.26300` (`MINGW64_NT-10.0-26300`), `rustc 1.100.0` `x86_64-pc-windows-msvc`

## Report

### Outcome
Done. Root cause established with native job membership evidence and reproducible traces. Temporary candidate flag, instrumentation and probe were reverted; worktree is clean at the baseline revision. No production change, assertion change or task commit was retained.

### What changed
Only this archived investigation record was added. Temporary changes used for the investigation (all reverted with `git checkout --`):
- `CREATE_NO_WINDOW` temporarily added to `ai/src/exec/windows/supervision.rs` `creation_flags`.
- Temporary trace in `ai/src/exec/windows/lease.rs` around the settlement loop and `need_job_termination`, plus a temporary env-only `GEV_SE2_H2_R1_SKIP_TERMINATE` experiment switch.
- Temporary native helpers in `ai/src/exec/windows/native.rs` querying `JobObjectBasicAccountingInformation`, `JobObjectBasicProcessIdList`, process IDs and image names.
- Standalone temp native probe outside the repository (`child.exe` + `probe.exe`) using the same suspended-create / assign / resume sequence with no executor termination.

### Reproduction commands
Baseline (both pass):
```text
cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::supervision::normal_process_exit_is_reclaimed_with_complete_cleanup -- --exact
cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof -- --exact
```
With the temporary `CREATE_NO_WINDOW` flag, both fail exactly as reported in the H2b checkpoint (`terminate_job_calls()` observed `1`, expected `0`).

Instrumented trace runs:
```text
GEV_SE2_H2_R1_TRACE=1 cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::supervision::normal_process_exit_is_reclaimed_with_complete_cleanup -- --exact --nocapture
GEV_SE2_H2_R1_TRACE=1 cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof -- --exact --nocapture
GEV_SE2_H2_R1_TRACE=1 GEV_SE2_H2_R1_SKIP_TERMINATE=1 cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests::supervision::normal_process_exit_is_reclaimed_with_complete_cleanup -- --exact --nocapture
```
Native probe (temp directory, 5 repeats for `no_window`):
```text
rustc --edition=2021 -O child.rs -o child.exe
rustc --edition=2021 -O probe.rs -o probe.exe
./probe.exe none     <absolute child.exe path>
./probe.exe no_window <absolute child.exe path>
./probe.exe detached <absolute child.exe path>
```

### Observed state transitions

Baseline (no `CREATE_NO_WINDOW`) normal-exit test:
```text
loop=1 elapsed_us=52 leader_signaled=true active=Some(0) assignment=Confirmed qerr=None exit_known=true exit_code=Some(0) job=(total=1 active=0 terminated=0 assigned=0 ids=0)
```
No job member exists after the leader is signalled; `process_proved` is set on the first poll and no `TerminateJobObject` is called.

Candidate `CREATE_NO_WINDOW` normal-exit test:
```text
loop=1 elapsed_us=167 leader_pid=15044 leader_signaled=true active=Some(1) assignment=Confirmed qerr=None exit_known=true exit_code=Some(0) job=(total=2 active=1 terminated=0 assigned=1 ids=1 [pid=9444 img=conhost.exe])
TERMINATE_JOB loop=1 elapsed_us=287 ... reason={leader_signaled=true active=Some(1) assignment=Confirmed qerr=None}
TERMINATE_JOB_RESULT loop=1 elapsed_us=383 result=Ok(()) job=(total=2 active=0 terminated=0 assigned=0 ids=0)
loop=2 elapsed_us=10821 leader_signaled=true active=Some(0) ... exit_code=Some(0) job=(total=2 active=0 terminated=0 assigned=0 ids=0)
```
Repeated traces across runs showed the same `total=2 active=1`, sole member `conhost.exe`, and one termination at 274–342 us after cleanup entry.

Candidate `CREATE_NO_WINDOW` joint test (`drain = true`, final-drain panic):
```text
loop=1 elapsed_us=172 leader_pid=3456 leader_signaled=true active=Some(1) assignment=Confirmed qerr=None exit_known=true exit_code=Some(259) job=(total=2 active=1 terminated=0 assigned=1 ids=1 [pid=23796 img=conhost.exe])
TERMINATE_JOB loop=1 elapsed_us=342 ... reason={leader_signaled=true active=Some(1) ...}
loop=2 elapsed_us=10688 ... active=Some(0) ...
```
This is the same single pre-proof termination, not a repeated proof or emergency replay. In the same test's `drain = false` (running flood) case, the leader was still live and the job held both `helper.exe` and `conhost.exe` (`total=2 active=2`), so that case's termination is expected and unchanged.

Temporary skip-termination experiment under `CREATE_NO_WINDOW`:
```text
loop=1 elapsed_us=173 ... leader_signaled=true active=Some(1) ... job=(total=2 active=1 ... [pid=7000 img=conhost.exe])
loop=2 elapsed_us=10519 ... leader_signaled=true active=Some(0) ... job=(total=2 active=0 ...)
test ... ok
```
With the termination skipped, the conhost member disappears before the next poll and cleanup is still `Complete` with `Exited(0)`/`Exited(259)`, `live_members == Some(0)`, and zero termination calls. The joint test also passed under the same skip experiment.

Standalone native probe (no executor involvement):
| Variant | Leader exit | Extra job member | Delay from leader exit to job active=0 |
|---|---|---|---|
| `none` | ~109.7 ms | none | 0 us |
| `detached` | ~107.1 ms | none | 0 us |
| `no_window` | ~121.9–127.8 ms (5 runs) | `conhost.exe` appears ~2.2–3.0 ms after resume; sole member after leader exit | 1912–2451 us (5 runs: 2364, 2428, 2451, 2116, 1912 us) |
| `no_window` earlier | ~124.5 ms | `total=2 active=1` conhost after leader exit | 2364 us |

Probe `JobObjectBasicProcessIdList` returned the actual member PID and image name `conhost.exe`; this is job-reporting evidence, not inference from system-wide process lists.

### Root cause
`CREATE_NO_WINDOW` causes Windows to create a hidden-console host process, `conhost.exe`, for the console-subsystem child. Because the suspended child is assigned to the private Job Object before resume, the console host is created as a job member. It is a real live member of the job (`total=2`, active count includes it), not stale accounting or a test-harness artifact.

At normal leader exit:
1. The executor sees the leader signalled (`leader_signaled=true`) and queries the job's active count.
2. Windows has not yet torn down the console host: `active=Some(1)`, with the sole member identified as `conhost.exe`.
3. `cleanup_windows_lease` reaches the existing branch:
   `need_job_termination = assignment in Confirmed/... && (!leader_signaled || active > 0)`.
   Because `active > 0`, it invokes `TerminateJobObject` once.
4. The termination kills/races the hidden console host; the next poll sees `active=Some(0)`. The 10 ms poll slice then runs before the proof loop observes zero and returns `Complete`.

Without `CREATE_NO_WINDOW` the console-subsystem test helper attaches to the parent console, so the job contains only the leader (`total=1`); the first poll after leader exit sees `active=0` and never enters the termination branch. `DETACHED_PROCESS` likewise produces no console host member and no termination.

The same branch explains both failures:
- `normal_process_exit_is_reclaimed_with_complete_cleanup` observes one `TerminateJobObject` despite a normal exit.
- `joint::running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof` (`drain = true`) observes that same pre-proof termination before the drain panic. It is not a second/replayed process-proof termination.

### Classification against the required conclusions
1. **Additional termination legitimate and necessary:** Legitimate under the current executor contract — it targets a real live Job Object member (`conhost.exe`) created by Windows for the hidden console, and the branch intentionally terminates any live job member after the leader exits. It is not strictly necessary for eventual reclamation in these normal-exit scenarios: conhost exits on its own ~1.9–2.45 ms after the leader, and the temporary skip-termination run still produced complete cleanup and passing tests. It is the executor's deliberate immediate cleanup response rather than waiting for the OS helper to self-exit.
2. **Existing test expectation too restrictive:** Yes for the candidate hidden-console policy. Both assertions encode the parent-console fixture assumption that a normal leader exit leaves the job empty at the first settlement poll (zero active members). With `CREATE_NO_WINDOW`, the OS adds a transient `conhost.exe` job member, so one pre-proof `TerminateJobObject` is the correct current-path behavior even though outcome/cleanup remain complete. The assertions are not detecting an unclean result or a repeated proof.
3. **CREATE_NO_WINDOW exposes an executor defect:** No defect in the branch logic was found. The executor observably sees a real active member and performs exactly one termination before proof; counts, exit code, cleanup and post-proof behavior remain correct. It does expose a semantic consequence of the hidden-console architecture: normal exit now performs one job termination and pays the 10 ms settlement poll slice. Future job active-process/commit accounting (H4) will also include `conhost.exe` in the job.
4. **CREATE_NO_WINDOW unsuitable for current executor architecture:** Not technically unsuitable for correctness (native shell execution, output, exit, timeout/cancellation and cleanup remain sound; H2a/H2b already established hidden console compatibility). It is incompatible with the strict "normal exit does not invoke `TerminateJobObject`" expectation as currently tested, and it changes normal-exit cleanup timing/accounting. Whether that is acceptable is a policy decision, not an executor bug.

### Recommended next action / smallest defensible correction
No production executor correction is indicated; do not special-case `conhost.exe`, add sleeps/grace periods, or weaken cleanup checks. The smallest defensible correction, if H2b proceeds with `CREATE_NO_WINDOW`, is test-side only: model the real hidden-console job membership in the two affected expectations (allow/require the single pre-proof job termination caused by the OS console host, while retaining zero `terminate_process` calls and forbidding any post-proof/repeated termination). If the strict zero-termination-on-normal-exit invariant is required unchanged, keep the existing parent-console creation flags and do not land `CREATE_NO_WINDOW`; that is an owner policy choice.

### Verification
- Baseline tests both passed before temporary changes and again after restoring all files.
- With temporary `CREATE_NO_WINDOW`, both exact tests failed deterministically at the reported assertions (`left: 1`, `right: 0`).
- Instrumented runs and the standalone probe reproduced the `conhost.exe` job member, active counts and timing above.
- Temporary changes reverted: `git status --short --branch` clean at `9da5c5e813e5219b0db90287efa4d65b200c9c82`; `git diff --check` clean.

### Left over / uncertainty
- Only one native Windows host/build (`10.0.26300`) was probed; no other Windows builds or CI runs were used (boundary: no full CI).
- The exact `TerminateJobObject` outcome for the console host is a race with its natural exit; the executor still reaches `Complete` either way. No claim is made about other console hosts/terminal configurations beyond the observed OS behavior.
- The ~10 ms settlement-slice delay under hidden console is observable from traces and remains even when conhost exits before the next poll; it was not changed or optimized during this investigation.
- No production fix or assertion edit was requested/applied; H2b remains stopped pending owner review.
