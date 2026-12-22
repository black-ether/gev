# SE2-H-E1 — Independent combined host-safety evaluation

Agent: Codex
Started: 2026-12-22 14:29:06 +08:00
Completed: 2026-12-22 14:53:29 +08:00

## Not-yet

Evaluated `feat/se2-host-safety` at `26089ccb3db14163f8f28b48e19b93de55514800` against ancestor `34186ca0efd418a741d500e591f444c0dbe334a8`. Return to the implementation lineage. The granted extension path regressed, the process-count contract fails on Windows, and the macOS closure proof has a counterexample. The launcher check also fails. Required H2 desktop evidence remains incomplete. **Keep hosts disabled.** No final CI or packaging at this checkpoint.

I used `MAP.md:176–223` for orientation. Authority in `../gev-docs/` is `context/SE2-H-IMPLEMENTATION-PLAN-PI.md` (Plan, especially 13–66 and 441–510), `SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md` (R2 including the C1–C3 amendments), and `SE0-FINAL-AMENDED-SPECIFICATION.md` (SE0 A7, A9, A11). Their SHA-256 prefixes in that order are `76C9D93385A7`, `5A65C2F8BE35` and `2028C9376439`. C1 requires both admission and a per-job commit ceiling. I applied Plan §8 independently of the implementation checkpoints. References below are at the evaluated commit unless specified. `W/` means `ai/src/exec/windows/`.

## Ranked findings from tests and source inspection

### 1. High · H1 breaks approved environment inheritance on Windows

**Reproduced on the existing CLI.** `cli/src/extensions.rs:640–691` copies `vars_os()` for an approved extension, replaces the managed data directory and requests a complete replacement environment. `ai/src/launch/windows.rs:247–259` rejects every key containing `=`, including the Windows drive-current-directory key `=C:`. `ai/src/launch/windows/native.rs:187–190` returns before process creation. The baseline used `Command` with a managed override (`34186ca:cli/src/extensions.rs:640–660`). [CreateProcessW remarks](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw) describe the special entries and their propagation in custom blocks. This breaks Plan 76–98, 172–176 and 209–214.

Run from each revision on drive C with the fixture manifest present.

```powershell
cmd.exe /d /c "cd /d . && cargo test --locked --offline --quiet --manifest-path cli/Cargo.toml --test cli_delegate extension_install_copies_declared_files_and_requires_an_explicit_grant"
```

Baseline passed 1/1. Checkpoint failed at `cli/tests/cli_delegate.rs:565` with status 1 instead of 513 and `launch environment entry 0 has an invalid name`. The cleared case at 537–546 succeeded. The checkpoint's `extension_dispatch_ignores_decoys_preserves_managed_env_and_does_not_inherit_handles` passed directly from PowerShell and failed through the same cmd prefix at line 1185. A small Rust probe listing only names beginning with `=` found none directly and `=C:` through cmd. Preserve legitimate inherited special entries, retain validation for ordinary keys and test both grant states, managed override and exit status in this environment. Keep the separate shell prepared-environment contract (`W/transport/encoding.rs:61–94`, SE0 A7) explicit at integration.

### 2. High · H4 fails the total-membership requirement

**Confirmed contrary to Plan 403–406 and R2 665–705 (C2 F1).** The flag is set correctly. Refusal of an excess ordinary child and a ceiling on all associated processes are different properties. [H4c lines 14–22 and 40–43](exp-se2-h4c-native-resource-verification-1222-1355.md#L14) measured 4 active at 3, 5 at 4 nested and 6 at 5 under both shells. `W/tests/resource_verification.rs:371–486,698–744` accommodates the extra member. Its control sets 64, and `W/tests/support.rs:319–387` assigns already-spawned children to the inner job. That alone does not test creation by an inner-job member.

**Independent small native controls** on Windows x64 build 10.0.26300. A private job used kill-on-close, 256 MiB job commit and the indicated process flag. CPython 3.14 via ctypes and `_winapi` created a suspended `CREATE_NO_WINDOW` leader, assigned then resumed it. The leader attempted three concurrent 900 ms sleepers. I sampled basic accounting and PID lists with image lookup about every 10 ms, with a six-second outer bound.

| Active flag | Child creation | Successes / refusals | Sampled active peak | Final active |
|---|---|---|---|---|
| 3 | Shared console | 2 / 1 (1816) | 3 Python + 1 conhost | 0 |
| 3 | Separate `CREATE_NO_WINDOW` per child | 2 / 1 (1816) | 3 Python + 3 conhost | 0 |
| Unset, flags `0x2200` | Shared console | 3 / 0 | 4 Python + 1 conhost | 0 |

All started sleepers and leaders exited 0. The unset control isolates the flag at the OS level. The production supervisor also reached **6 at 3** with separate hidden consoles in the retained-tree probe below. In an additional supervisor fixture at 4, leader 23416 spawned 26680, which created and joined an inner job before attempting three 700 ms grandchildren. The ancestor listed both successful grandchildren (19304, 17628), both ancestors and conhost 18384. Third creation failed 1816. Result `Exited(0)`, `Complete`, reclaimed. This supports ancestor enforcement in that topology.

**Decision required.** An explicit specification qualification could accept Windows creation enforcement with system-created members accounted for separately in the claim, while retaining all members for settlement and job accounting. If an absolute membership bound is required, return for a mechanism correction and proof. Neither a universal +1 allowance nor changing 256 to 255 follows from these observations. Preserve genuine nested and flag-off controls in verification. No policy value changed here.

### 3. High · H3 permits an insufficient macOS sweep bound

**Source counterexample, conditional exposure.** `ai/src/exec/unix.rs:1892–1959,1968–2035` requires enumeration, takes the maximum of highest + 1, a readable `kern.maxfilesperproc` and finite hard `RLIMIT_NOFILE`, and sweeps an **exclusive** upper bound. `ai/src/exec/unix/tests.rs:881–914` explicitly accepts `(Some(300), None, None) → 301`. A failed sysctl with infinite or unavailable hard limit reaches that case. If allocation is permitted above 300, a concurrent nonparticipant can create inheritable fd 301 after inventory and before fork, even by ordinary allocation with dense slots. A targeted duplication can go higher. The child stops at 300. The launch mutex serializes participating launches only. The reasoning at 1928–1940 misses the exclusive endpoint and assumes lowest-slot allocation for every operation. See [XNU descriptor allocation](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L1116-L1148).

Separately, the second `proc_pidinfo` result accepts any positive byte count. Sizing slack of 64 entries does not certify completeness. [XNU's list implementation](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/proc_info.c#L461-L520) and [H3a-M 139–147](audit-se2-h3a-m-macos-feasibility-1222-0045.md#L139) support the possibility of a positive partial list. A full buffer is ambiguous. An omission matters when an existing high fd also exceeds the other components.

The usual stable, readable allocation cap covers ordinary new allocations. Complete enumeration covers high descriptors surviving lowered soft or hard limits, including an inherited high fd if enumerated. Privileged lowering of the system cap remains untested. It is neither sufficient by itself to demonstrate escape nor necessary for the first counterexample. I observed no native leak and identified no actual concurrent creator of that fd in a running host. Plan 307–341 requires a defensible bound even on failure. Require complete inventory and a reliable bound on intervening allocations or refuse before fork. Check byte sizing and response shape, use bounded retry or refusal on saturation, and test the inventory-to-fork interval with a barrier.

### 4. Medium · H1's reviewed launch detector is red

`python scripts/check-windows-launchers.py` exited 1 (25 reviewed, 51 findings, 26 path-test-only). `scripts/check-windows-launchers.py:152–158,302–323,339–354,365–391` expects `Command::new(rrg)`. H3b-M changed `cli/src/document.rs:473` to `let mut command = Command::new(rrg);`. The check reports both an unreviewed site and a stale entry. The enclosing cfg at 468 excludes Windows. Refresh this precise reviewed entry and rerun the [H1c positive control](feat-se2-h1c-launcher-1221-2121.md#L25). No Windows bypass was demonstrated.

## Verification gaps and conditional risks

### 5. Medium · H2 manual gate remains open

[H2a 185–206, 281–294](exp-se2-h2a-probes-1221-2139.md#L185) covers GUI and console parents, console APIs, code pages 65001, expected mode failures on pipes, complete markers/EOF, generated private-console Ctrl+Break and a detached negative control. The owner observed GUI Parent visible, Hidden invisible, interactive character-device echo and physical Ctrl+C reaching both child and wrapper. [H2b-R1 line 41](feat-se2-h2b-r1-hidden-console-policy-1221-2236.md#L41) explicitly carries forward **no physical Ctrl+Break** and **no separate ordinary conhost versus Windows Terminal as default** evidence. Plan 225–254 and 449–451 make missing observations fail. Record the desktop matrix with OS, terminal, parent, visibility, key delivery and structured results, or obtain an explicit revision of the gate. No new interactive failure was observed.

### 6. Medium · H3 marking failure and overlap lack direct production-path proof

[H3b-M 184–221](impl-se2-h3b-m-macos-descriptor-inheritance-1222-1003.md#L184) accurately identifies the missing Darwin fault test. `ai/src/exec/unix.rs:1892–1912` skips EBADF, retries EINTR and otherwise sends stage 8. The [broken research sweep](audit-se2-h3a-m-macos-feasibility-1222-0045.md#L148) used errno 9, which production skips. A pure missing-inventory test exercises the combiner. Neither proves production failure through the parent. `ai/tests/se2h3b_macos.rs:369–414` starts ungated strangers after a 300 ms sleep. This checks steady state without forcing overlap. Lines 545–634 test gate discipline and wall time. The measured research costs of 2.0 ms at 10,240 on ARM and 26.7 ms at 46,080 on Intel are observations. EINTR retries preclude a literal syscall-count bound.

Use a native test-only seam at the mark operation to exercise EINTR then success and an unexpected errno, stage 8, `SpawnFailed`, no exec marker and clean custody. Force overlap around pipe creation and test inventory failure pre-fork. A separate timing concern in `ai/src/exec/unix.rs:94–96,452–488,562–607` is that the last cancellation check now precedes enumeration, allocation and two limit queries. Cancellation during that work can reach fork before the next observation. Recheck after the new work and test that window. SE0 A7 permits brief Unix execution during spawn. I did not demonstrate an escaped process or a changed terminal outcome.

### 7. Medium · The Unix dependency inventory needs explicit host boundaries

I checked locked normal CLI trees for Windows x64, Linux x64 and macOS ARM64/x64 and searched available Rust sources for process creation. This extends [H3a 120–137](audit-se2-h3a-descriptor-inheritance-1221-2321.md#L120). It is a point-in-time audit, with no claim of exhaustive detection of indirect calls, macros or platform internals.

- On macOS and Linux, `cli/src/ask.rs:92–110` → `cli/src/prepare.rs:295–316` → `cli/src/setup.rs:162–171` → `cli/src/prompt.rs:115–128,258–263` can read terminal events during credential setup. Active `crossterm 0.29.0` events use `src/event/source/unix/mio.rs:122–132` on SIGWINCH. A failed size query in `src/terminal/sys/unix.rs:99–104,269–295` can spawn `tput` via `Command::output` outside the gate. The separate model picker also reads events (`cli/src/main.rs:315`, `cli/src/model_picker.rs:557–560`). H1c correctly excludes this Unix path from Windows. Setup precedes dispatch today. Before attachment, prove this fallback cannot overlap a macOS launch window or bring it under the same gate. Include future approval prompts (Plan D9, 328–341).
- Linux keyring selection (`ai/src/gevcard/policy.rs:503–516`, `ai/src/gevcard/keyring.rs:437–464`) can reach Secret Service. See `keyring 4.2.0/src/v1.rs:109–122`, `zbus-secret-service-keyring-store 1.0.1/src/service.rs:26`, `secret-service 5.2.0/src/blocking/mod.rs:44` and `zbus 5.19.0/src/address/mod.rs:67–70`, `transport/mod.rs:139–142,237–238`, `transport/unixexec.rs:70–81`. A session address selecting `unixexec` can spawn a transport child. Linux executor pipe creation is atomic. No actual transport invocation, overlap or leak was shown. Neither path justifies a general claim that dependencies never spawn.

## Combined source and evidence review

### Windows acquisition, isolation and console cleanup

- `cli/src/extensions.rs:231–268,331–362,640–669` and `cli/src/document.rs:67–87,442–465,498–507` retain selection of a canonical checked extension and a lexical absolute rrg, respectively. Extension keeps inherited streams, Parent, cwd and exit propagation subject to finding 1. Captured rrg uses Hidden, null stdin, inherited environment, separate pipes and the existing failure class. `ai/src/launch/windows.rs:51–120,141–223,267–298` and `ai/src/launch/windows/native.rs:28–130,183–259` pass the chosen application directly. UTF-16 quoting emits 2n+1 backslashes before a literal quote and 2n before the closing quote, with the 32,767-unit ceiling. The [H1b-R1 issue](audit-se2-h1b-r1-1221-2101.md#L32) was corrected in `W/transport/encoding.rs:170–205`. See [H1a](feat-se2-h1a-launcher-1221-2017.md), [H1b](feat-se2-h1b-launcher-1221-2033.md) and [H1c 15–33](feat-se2-h1c-launcher-1221-2121.md#L15).
- Ordinary endpoints stay private. Only temporary stdio copies enter the handle list. The launcher disables inheritance for an empty list and releases initialized lists and copies on return or unwind. Piped stdin supplies EOF. Output drains concurrently, wait uses process signal, kill targets the direct process and drop closes handles. `ai/src/launch/windows/native_tests.rs:28–309` and `W/tests/launcher.rs:31–438` cover decoys, native argv/env, status, drain, overlapping lists with real writers, retained failed assignment, unrelated-child EOF versus a deliberately unrestricted holder, and preparation/creation failure with handle-count recovery.
- `W/supervision.rs:478–575,67–251` restricts child handles to stdin and the common output writer. Creation stays hidden and suspended. Successful assignment and parent child-end closure precede the final cancel-then-deadline check and resume. Assignment or handle-close failure prevents resume. An ambiguous resume stays uncertain. `W/combined.rs:61–185` gives observed process completion priority over cancellation and timeout. The [H2b stop](feat-se2-h2b-windows-console-1221-2208.md#L5) and [cleanup investigation](debug-se2-h2-r1-hidden-console-cleanup-1221-2231.md#L46) explain transient conhost membership after leader exit. `W/tests/support.rs:1010–1067` permits zero or one pre-proof job termination on normal exit, requiring signalled leader, confirmed assignment, known positive count and no query error for a termination. No image exemption, added grace or post-proof replay. `W/tests/console.rs:345–654` and [H2b-R1](feat-se2-h2b-r1-hidden-console-policy-1221-2236.md#L13) cover both real shells, exit 7, EOF, cancellation, timeout and descendants.

### Unix closure and R3

`ai/src/exec/unix.rs:1366–1437,1698–1720,1851–1871,2048–2097` preserves session/group creation, signal reset, stdio duplication and cwd. Linux uses atomic CLOEXEC pipes and lifts low descriptors atomically. Two raw `close_range` intervals exclude only stdio and the CLOEXEC error writer. On range failure the child attempts to write the eight-byte stage/errno record and exits. No limit fallback. The parent rechecks the handshake on observed exit before natural classification (562–607). [H3b-L 56–111](impl-se2-h3b-l-linux-descriptor-inheritance-1222-0015.md#L56) reports 11/11 including EPERM and ENOSYS with no marker or retained custody (`ai/tests/se2h3b_linux.rs:137–405,447–706`). Shell execution requires permitted `close_range`, normally Linux 5.9+. No replacement of the accepted group cleanup or reaping engine.

On macOS the child marks before exec without enumeration or allocation. `ai/src/spawn_gate.rs:47–56`, `ai/src/exec/unix.rs:447–528`, `cli/src/extensions.rs:735–767` and `cli/src/document.rs:468–495` use one process-local gate for spawn, including pipe setup and executor parent child-end closure. Waits and drains occur outside it. [R1](fix-se2-h3b-m-r1-rrg-stdio-1222-1041.md) restored explicit capture of both rrg streams. Forward executor exclusion and reverse serialization address different directions.

[H3b-M-R2 29–64](SE2-H3b-M-R2.md#L29) traced a two-hop sibling-to-daemon writer under forced Linux exposure on both revisions. The original ARM holder remains unknown. Widened Darwin research controls saw captures in 236/300 ARM and 196/300 Intel ungated, 0/200 each gated. [R3 45–110](test-se2-h3b-m-r3-harness-launch-gate-1222-1236.md#L45) covers all 16 harness creation sites via `cli/tests/cli_pipes.rs:349–394,4269,4718`, preserving implicit stdio explicitly, without serializing waits or entire tests. This addresses harness overlap only.

I checked the completed [ARM](https://github.com/black-ether/gev/actions/runs/50973864976/job/157365556922) and [Intel](https://github.com/black-ether/gev/actions/runs/50973864976/job/157365556383) jobs once at `617922a428d44dc108a94612e0a0044b7cb34aea`. Each passed 12 macOS cases (serial), including high fds above lowered soft and hard limits, 10/10 isolated daemon-start repeats, parallel `cli_pipes` 67/67 and `cli_delegate` 29/29. See `.github/workflows/h3b-macos-verify.yml:48–73`. No subsequent diff in the Unix executor, shared gate or CLI source/tests. These are targeted predecessor runs.

### Windows measurement, enforcement and custody

**Admission passes on the reviewed x64 path.** `W/native.rs:128–208`, `W/resources.rs:23–51,76–183,202–217`, `W/transport/executor.rs:82–128,167–209` and `W/supervision.rs:346–477` use one internal policy. After validation, cancellation and deadline checks, `GetPerformanceInfo` supplies CommitTotal, CommitLimit and PageSize. Both byte products and the subtraction are checked. Query failure, zero page size, inversion, overflow, below-floor headroom or invalid policy or ceiling refuse with `SpawnFailed` before reservation, job or process. One measurement supplies the floor decision and `min(available / 2, cap)`, with no lower clamp. The candidate 1 GiB floor yields 512 MiB at equality. The 16 GiB cap and the setting of 256 processes remain unapproved.

`W/lease.rs:486–541` creates an unnamed non-inheritable job after reservation and submits the sized limits with kill-on-close, active-process and job-memory flags before stdio preparation and process creation. Ordering follows the source. The query barrier in `W/tests/job_limits.rs:69–132` is after assignment and before resume. Lines 135–238 and `W/tests/resources.rs:34–162,190–457` cover failure, charging and retention. A normal configuration failure rolls back without process or charge. A second independent disposal failure must retain any real setup residual (`W/lease.rs:396–456`). See [H4a](feat-se2-h4a-resource-admission-1222-1323.md) and [H4b](feat-se2-h4b-job-limits-1222-1340.md).

**Qualify exact readback.** In my pre-resume barrier test with unchanged candidates and synthetic 262,145 available 4 KiB pages, the sole measurement supplied 1,073,745,920 bytes, half 536,872,960. Windows returned 536,870,912 for `JobMemoryLimit`, 2,048 lower, with active limit 256. Exit 0, reclaimed. A standalone 256 MiB + 2,048 request likewise read back 256 MiB. This is consistent with page granularity and respects the ceiling. Distinguish exact arithmetic and submitted bytes from effective readback in `MAP.md:200–218` and tests.

**Commit enforcement satisfies R2 616–641, 856–859.** [H4c 16–28](exp-se2-h4c-native-resource-verification-1222-1355.md#L16) and `W/tests/resource_verification.rs:489–641,745–887` show a denied 64 MiB request under 48 MiB, one successful and one denied 72 MiB request under 96 MiB, and two successful 32 MiB controls. Both shells refused 640 MiB under 512 MiB and accepted 16 MiB. Error 1455 and exit 17 are fixture observations. A peak around 65.8 MiB or 154,214,400 bytes can accompany denial. Peak fields cannot establish successful commit or diagnose cause. Keep observed exit, crash, timeout and cleanup outcomes. No resource relabelling, monitoring or schema change is warranted.

The five [workloads](exp-se2-h4c-native-resource-verification-1222-1355.md#L30) peaked at 21 members and about 271 MiB across runs. `W/tests/resource_verification.rs:137–158,321–355,1117–1187` prints one preliminary sizing result for all workloads. Each dispatch measures afresh. The sampler queries a recorded raw handle without a synchronized final read, so a missed observation cannot prove a bound. Treat 32.47 GiB available and 16 GiB derived as context. Those printed limits are not individual job readbacks. The helper commits memory and touches endpoints (`W/tests/support.rs:388–484`). No working-set or concurrent-host capacity conclusion follows.

**Protection follows unresolved assigned execution.** `W/acquisition.rs:410–461,496–543`, `W/supervision.rs:607–652`, `W/lease.rs:621–660,756–776,823–899,1077–1368,1380–1443` and `W/combined.rs:193–231` keep the actual lease through uncertain cleanup and unwind. Settlement needs positive leader, assignment and job evidence. Query failure cannot stand for zero. An unassigned suspended child still requires exact-process cleanup. After process proof and job disposal a reader-only residual can remain (`W/tests/joint.rs:280–305`). Genuine ownership loss cannot guarantee containment. `W/registry.rs:19–32` anchors production custody across facades. `ai/src/exec/custody.rs:527–542,1183–1216,1275–1286,1320–1376,1850–1973` keeps charges through unresolved ownership, including retained owners beyond report visibility. Acknowledgment alone cannot discharge ownership.

[H4c 24–28](exp-se2-h4c-native-resource-verification-1222-1355.md#L24) reports 909 ms timeout and 77 ms cancellation with both processes signalled. A forced accounting failure preserved exit 17, charge and job limits of 9 and 16 MiB until recovery. I extended the double-panic fixture from `W/tests/emergency.rs:61–101` in scratch with spawn capture, a 700 ms timeout, three attempted separate-console children held for five seconds and the odd-page snapshot above. The supervisor preserved the original panic. After two attempts, custody was `Failed` with one charge. I read flags `0x2208`, limit 3, 536,870,912 bytes and **six active** (leader 25352, children 19852 and 5700, conhosts 5128, 21236 and 25348). Third attempt returned 1816. A new dispatch in the same fixture registry with 2 GiB available exited 0 with `Complete`. Total measurements rose from one to two, the first job still had six members and unchanged readback, and one charge remained. Fixture teardown explicitly terminated the job, verified zero and then recorded abandonment, leaving zero charged. Only the query-failure case demonstrates automatic recovery.

## Remaining conditions and verification boundary

- Correct findings 1, 3 and 4, resolve 2 against the governing text, close the H2 and H3 evidence gaps and account for dependency reachability. Re-evaluate one corrected revision. Only after acceptance run full cross-platform CI and release packaging on that exact revision (Plan 462–466).
- **Accepted separate work.** `cli/src/main.rs:247–252,311–332` separates daemon management, server and embedded routes. `cli/src/daemon.rs:1046,1212–1216,1320,1373–1391,1440–1472,1696` still needs self-start forward descriptor exclusion preserving stdio and handshake, macOS spawn-gate participation including ps, and Windows launch safety before co-hosting. The [concurrent log-open refusal](SE2-H3b-M-R2.md#L58) is separate from R3. The proposed metadata race is plausible and lacks syscall tracing. Editor Git (`tui/src/repo.rs:207–214`) runs in another binary and requires its own host gate. General Unix extension forward hardening remains separate from executor closure.
- **Before enablement.** Record explicit Windows policy approval and owner acceptance of Unix's lack of process and memory enforcement or defer Unix (R2 735–744, 866–868). Headroom is advisory. Enforce SE3's one-live-execution rule and race-free refusal while retained ownership exists, including rows hidden from `outstanding()` and evicted reports. Future concurrent hosts need aggregate policy across jobs. Custody capacity provides no such bound.
- **SE3 handoff** (Plan 468–500, SE0 A11). Keep the concrete executor for `resources()`, explicitly shut down at process exit independently of Session teardown, and never auto-abandon. Surface unresolved custody with exit 3 taking precedence while preserving underlying outcomes. Test Drained and Outstanding, blocked stderr, log failure, deadline and join behavior separately. Bound reporting and distinguish executor shutdown from blocking application I/O. Preserve SE1-F, Ctrl+C bridging, approval, recording, spill/quotas and disk failure, refusal routes and real-provider gates.

Fresh verification used locked offline Rust 1.100.0 MSVC on Windows, the two CLI selections, detector and bounded native probes above. The three additional `gev-ai` lib cases passed in a disposable export of `26089cc` using `cargo test --locked --offline --quiet --manifest-path ai/Cargo.toml --lib exec::windows::tests::resource_verification::e1_ -- --nocapture` (two initial cases, then the grandchildren case separately). Only test helper and fixture files differed under `ai/src` after line-ending normalization. No repository code or policy changed. The production diff preserves Session and the custody core. `ai/Cargo.toml:77–89` extends features of the pinned Windows bindings. No added crate, runtime configuration, shutdown wiring or spill work entered the implementation. Historical [H4b 17–26](feat-se2-h4b-job-limits-1222-1340.md#L17) and [H4c 45–50](exp-se2-h4c-native-resource-verification-1222-1355.md#L45) include 25 launcher, 185 Windows executor, 26 delegate and 49 pipe passes. I did not rerun the remaining AI or CLI targets, editor or rrg suites, full builds, Linux or macOS binaries, privileged limit changes, or interactive desktop tests. No CI dispatch, packaging, host attachment, SE3 implementation, push or merge.

## Original prompt

```text
# SE2-H-E1 — Independent combined host-safety evaluation

Follow Flowork's evaluation procedure.

Branch: `feat/se2-host-safety`
Evaluated checkpoint: `26089cc`
Pre-H baseline: `34186ca`

H1–H4 are accepted at the implementation-checkpoint level. Perform independent evaluation of the combined implementation against the authoritative specifications.

## Authoritative references

- `C:/Users/ncode/scripts/gev-docs/context/SE2-H-IMPLEMENTATION-PLAN-PI.md`
- `C:/Users/ncode/scripts/gev-docs/SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md`
- `C:/Users/ncode/scripts/gev-docs/SE0-FINAL-AMENDED-SPECIFICATION.md`

Read the current MAP and relevant archived H1–H4 implementation, correction and verification records.

H4c report:
`tasks/archive/exp-se2-h4c-native-resource-verification-1222-1355.md`

## Evaluation scope

### H1 — Windows launch safety
Verify restricted handle inheritance, argument encoding, migrated launch sites and preservation of launch behavior.

### H2 — Windows console policy
Verify hidden-console behavior, interactive extension compatibility, process assignment and cleanup guarantees.

### H3 — Unix descriptor inheritance
Verify Linux fail-closed close_range behavior, macOS descriptor closure and bound calculation, shared launch-gate coverage and the R3 test-harness correction.

Assess the documented macOS enumeration assumptions, privileged limit-lowering residual and marking-failure verification gap.

### H4 — Resource protection
Verify exact measurement, checked sizing, admission ordering, Job Object enforcement, single-snapshot propagation, custody retention and release.

Evaluate the H4c findings that system-created conhost membership can exceed the configured active-process limit and PeakJobMemoryUsed can include denied allocations.

Determine whether these behaviors satisfy the accepted specification or require an explicit qualification or correction.

### Cross-cutting invariants
Inspect failure paths, cancellation, timeout, cleanup, resource ownership, outstanding custody and interactions between H1–H4.

Verify that resource protection remains attached to unresolved execution custody.

## Deferred obligations

Distinguish accepted deferrals from current implementation defects:

- Daemon self-start forward descriptor exclusion.
- Daemon and macOS ps launch-gate participation.
- Editor Git launch safety.
- Concurrent daemon log-opening race.
- Future concurrent-host aggregate resource policy.
- SE3 one-live-execution invariant.
- Final owner approval of resource policy.

## Verification approach

Prioritize source inspection, invariant analysis, existing native evidence and targeted adversarial probes where evidence is insufficient.

Do not rerun all historical experiments mechanically.

Report confirmed findings separately from hypotheses and platform-specific verification limitations.

## Boundaries

Independent evaluation only. No production changes, policy changes, host enablement, SE3 implementation or merge.

Target active evaluation time: 20–30 minutes. Do not spend time continuously polling remote CI.

Return an explicit Accept or Not-yet verdict, with severity-ranked findings, exact source references, supporting evidence and remaining enablement conditions.
```
