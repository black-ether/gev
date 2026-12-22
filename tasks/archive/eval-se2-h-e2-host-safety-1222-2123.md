# SE2-H-E2 — Focused independent reevaluation of combined host-safety corrections

Agent: Codex

Started: 2026-12-22 21:23:54 +08:00

Completed: 2026-12-22 21:38:14 +08:00

I captured the start time after reading Flowork and fetching origin, before the substantive review.

## Not-yet

**Evaluated `feat/se2-host-safety` at `0fec8b0b382f9e07608af64e12aa5fbf4faf8832`.** The combined implementation is its parent, `198b51ef20bf5f967e3e78508b71b97f254d5b2c`. Only the desktop evidence record separates them. Keep hosts disabled. Correct and reevaluate H3 before full CI or packaging.

Five findings close at this checkpoint. The macOS tests passed on both architectures, but they did not exercise the sequence below. I found a conditional gap in descriptor exclusion, with no observed native leak.

| H-E1 | Disposition at this revision | Decisive evidence |
|---|---|---|
| 1 · Windows extension environment | Closed | The launcher preserves hidden entries when inheritance is granted. Ordinary validation and the stricter prepared shell path remain separate. |
| 2 · Windows active membership | Closed under Plan A2 and R2 A1 | The ancestor job refused the excess grandchild and counted the console host. The flag-off control admitted all three. |
| 3 · macOS sweep bound | **Open, high** | A hard limit read after inventory cannot bound earlier allocations when the system cap is unavailable. A short result can still be incomplete. |
| 4 · Launcher detector | Closed | The reviewed non-Windows rrg line matches. The consolidated scan passes with the original pattern set. |
| 5 · Desktop evidence | Closed under Plan A1 for initial integration | Physical Ctrl+Break and the default-terminal comparison are explicitly deferred. |
| 6 · macOS failure and overlap | **Partly open, medium** | The failure and cancellation paths now have native evidence. The barrier only synchronizes loop startup. Deadline expiry during preparation lacks a dedicated case. |
| 7 · Dependency launches | Closed for current scope | Review covers `tput` and `unixexec`. Recheck overlap before attachment. |

### Revision and authority

After `git fetch origin`, HEAD and `origin/feat/se2-host-safety` agreed, with a clean starting tree. `git merge-base --is-ancestor` succeeded individually for each revision below against that tip. C1 and C2 branched from the original implementation. Their disjoint changes match the consolidated tree. The tested Darwin sources, workflow, gate, CLI sources and CLI tests match `ebf2b7c`. No Session, custody core, dependency, manifest, lockfile, host attachment, spill or recording change since E1.

| Input | Verified commit |
|---|---|
| Original implementation | `26089ccb3db14163f8f28b48e19b93de55514800` |
| [H-E1](eval-se2-h-e1-host-safety-1222-1429.md) | `be738cc63fb09f4791f05c8dfadeb02bb2640698` |
| [C1 Windows](fix-se2-h-c1-windows-1222-1610.md) | `2ba9677c676fcf9c276d0448ae44e2b8c49e7026` |
| [C2 macOS](fix-se2-h-c2-macos-closure-1222-1634.md) | `f8ca5e30a2998ecf5c40f3bd68a0c7cdcf03e7a3` |
| Consolidation | `198b51ef20bf5f967e3e78508b71b97f254d5b2c` |
| [H2 desktop record](verify-se2-h2-desktop-1222-2036.md) | `0fec8b0b382f9e07608af64e12aa5fbf4faf8832` |

SHA-256 of the supplied files under `C:/Users/ncode/scripts/gev-docs/`, measured on disk with `Get-FileHash`.

| Authority | SHA-256 |
|---|---|
| Plan · `context/SE2-H-IMPLEMENTATION-PLAN-PI.md` | `09C5E6DD3FC2AE3BF80ED9F9B2443D14ADC630E90D4EDC5DB7CA0E4E6EC92F20` |
| R2 · `SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md` | `FC77E1D7616C70F9A6136A60817BCF2DBA774330B23AF2BE6D403262E2E15E27` |
| SE0 · `SE0-FINAL-AMENDED-SPECIFICATION.md` | `2028C9376439706564A9CB5D8A08BD470A67A0F0E238A807121B51705B670224` |

Plan §§2–10 and amendments A1–A3 (549–645), R2 C1–C5 and amendments A1–A2 (925–955), SE0 Part A and its application-lifetime addendum govern this review. I confirmed all three owner decisions. Plan A3 and R2 A2 accept initial Linux/macOS integration without equivalent process-count limits, memory limits or resource admission. A single command can still exhaust resources. Monitoring and other protection remain research without a commitment. H3, cancellation, timeout, cleanup and custody still apply.

### #3 · What the macOS sweep can prove

`U` denotes `ai/src/exec/unix.rs` and `M` denotes `ai/tests/se2h3b_macos.rs`.

**Improvement.** U:2104–2124, 2143–2243 requires a nonempty inventory and a positive system cap or finite hard limit. It checks byte counts, alignment and growth before accepting the list. The checked maximum includes highest + 1 and rejects an unrepresentable endpoint. E1's `(300, None, None)` now refuses before fork. An inventoried high fd stays inside the sweep even after limit lowering. M:274–368 covers targeted duplication to fds 300 and 1023 and fd 200 above a soft limit or both limits lowered to 64. The latter runs still had a larger system cap.

With a stable system cap the allocation argument covers sparse as well as dense targets. XNU [clamps the soft limit to the system cap](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_resource.c#L1610-L1619). [Ordinary allocation](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L1116-L1158), [dup2](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L2320-L2354) and [F_DUPFD](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L2668-L2686) respect that exclusive limit. A stable finite hard limit also bounds the soft limit.

**Counterexample to U:2060–2102.** The proof needs a bound spanning the allocations that can reach fork. Comparing the limits at fork with the values read during preparation misses an earlier interval.

1. Start with soft and hard `RLIMIT_NOFILE` of 1,024, `kern.maxfilesperproc` of 10,240, an ordinary inheritable file on fd 3 and the spawn pipes present. The fill at U:2176–2184 returns fds 0–12.
2. Before the limit reads, a thread outside the launch mutex completes `dup2(3, 200)`, then sets both `RLIMIT_NOFILE` values to 64. The launch gate serializes participating spawns only. [XNU permits this reduction without privilege](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_resource.c#L1160-L1176). [Native H3a-M M2](audit-se2-h3a-m-macos-feasibility-1222-0045.md#L139) and M:302–323 confirm that lowering leaves the high descriptor open.
3. Suppose `sysctlbyname` fails. U:2210–2242 accepts the later hard limit of 64. Neither cap increases. The result is `max(13, 64) = 64`. [Fork can copy the settled ordinary fd](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L907-L943). U:1911–1930 never visits 200 and U:2303–2305 proceeds to exec.

I found no production CLI thread doing this. A readable, stable 10,240 system cap covers the example. No privileged change was required or tested. Lowering it before its read could create a similar interval with an infinite hard limit. A privileged increase enabling larger targets after the read remains outside C2's stated guarantee.

**Inventory qualification.** The inventory check at U:2130–2141, 2185–2201 treats a short fill as proof of completeness. In [XNU's list implementation](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/proc_info.c#L461-L520), the fill samples table capacity *before* taking the enumeration lock. With a 25-slot table the sizing call offers 45 entries. The fill can internally limit itself to 25. If the table grows and 26 descriptors are open by the locked walk, XNU can return 25 of 26. That is a short result to the caller. The [iterator selects settled entries](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/sys/filedesc.h#L264-L267), [skipping reservations](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L644-L667), and [duplication can finish later](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_descrip.c#L524-L550). A stable allocation bound still covers the omitted new fd. This case alone shows a proof gap, without showing an escape.

**Targeted local check.** In disposable scratch I compiled the unchanged bodies at U:2104–2124, 2143–2204, 2210–2243 and 1911–1930 with scripted libc responses and a mark recorder using Rust 1.100.0 on Windows. This checked Rust decisions only. It did not emulate Darwin scheduling or establish a native leak.

| Scripted observation | Result |
|---|---|
| Sizing −1/0/7 bytes or fill −1/0/7/168 for 160 offered | Refused |
| Four full fills after repeated 160-byte sizing | Offered 160, 320, 640, 1,280 then refused |
| Full then short with highest 200, only hard 64 | Bound 201, visited 200 |
| Highest 12, no system cap, hard infinite | Refused |
| Highest 12, system 10,240 or only hard 1,024 | Visited 200 in both |
| Highest 12, system unavailable, only hard 64 | Last visit 63, missed 200 |
| 200 bytes returned for 360 offered, highest 24, system 10,240 | Accepted, visited 25 via the cap |

**Required for closure.** Establish a reliable ceiling for the whole interval including pending allocations, or refuse before fork. Keep existing high descriptors within the sweep and retain checked endpoints and bounded retry. Cover the hard-only lowering case and kernel-side short results.

### #6 · Native verification and remaining proof

I verified checkout SHAs, completed steps and logs for [run 51012611206](https://github.com/black-ether/gev/actions/runs/51012611206) at `ebf2b7c71da9c042a6ebafe1570c57776adfaaed`. Both [ARM64](https://github.com/black-ether/gev/actions/runs/51012611206/job/157593838501) and [Intel](https://github.com/black-ether/gev/actions/runs/51012611206/job/157593842119) passed. Both had soft 10,240 and unlimited hard limits, with system caps 10,240 and 46,080 respectively. Earlier ARM64 cancellations were runner acquisition failures per the supplied history and contribute no test result.

Per architecture, gev-ai passed 451 lib, 17 `se2h3b_macos`, 17 `se2a1_unix`, 5 probes, 5 reclamation, 14 `se2a2_unix`, 48 `se2a3_unix` and 7 `se2h2_unix`. The focused H3b and H2 targets ran serially. gev-cli passed 10 isolated concurrent-start repeats, parallel `cli_pipes` 67 and `cli_delegate` 29. The CLI binary reported 168 passed and two ignored bundle tests. This resolves C2's pending native result for the tested predecessor.

- **Marking.** U:1911–1959 retries the same fd on EINTR, skips EBADF, and sends any other errno through the eight-byte stage-8 handshake (U:224, 1216–1225, 1305, 1717–1739, 2333–2363). M:656–736 confirms inventory refusal, EINTR followed by success, and EIO producing the closure-specific `SpawnFailed`, no touch marker, complete cleanup and a subsequent successful launch. The injected EINTR hits the first attempted slot, which the test does not require to be the sentinel. The finite range bounds descriptor positions, with extra attempts possible on EINTR.
- **Control window.** After successful preparation U:478–508 checks cancellation before monotonic expiry, then extracts pointers and forks. M:741–776 blocks inventory, cancels, releases and observes `Cancelled`, complete cleanup and no marker. Bound acquisition failure itself returns `SpawnFailed` first. There is no forced deadline-only or simultaneous-expiry test here. Marker absence alone cannot distinguish a prevented fork from a quickly stopped child. Unix can still run briefly after the last check.
- **Custody.** M:82–86 uses the real supervisor with no registry reservation (U:287–328). Its cleanup results do not directly measure registry charges. On the registered path, `unix_shell.rs:609–643` reserves first. The guard cancels the reservation on pre-fork returns and disarms after fork (U:391–395, 515–548, 1186–1207). Handshake precedence, cleanup, final drain, unwind and explicit settlement remain intact (U:581–625, 657–737). Session/group creation, signal reset, stdin EOF, merged output, cwd and the handshake writer survive the change (U:2246–2306).
- **Overlap remains unproved.** M:786–852 releases one barrier before either loop. The executor can finish all 40 rounds before the churn thread first checks the stop flag. Failed duplications are ignored. Even on success the test samples a target **before** calling the executor. That fd may be inventoried or gone by fork, and a different intervening target is never queried. Stranger output is discarded. M:387–416 still waits 300 ms. Neither case establishes reverse exclusion during acquisition. [H3a-M](audit-se2-h3a-m-macos-feasibility-1222-0045.md#L159) proves the underlying hazard and gate benefit with widened research windows.

**Required evidence.** Synchronize at the actual acquisition and post-inventory/pre-fork boundaries. Demonstrate a competing participant blocked through the pipe window and released before wait, with an ungated positive control. Require successful creation of a known non-CLOEXEC target above the inventory, keep it open through fork and query that exact fd or prove pre-fork refusal. Include the #3 schedule, forced expiry and cancellation precedence, and check registered settlement. Repeat the affected native cases on both architectures.

**Scope note.** U:1942–2058 exposes process-global fault setters under `cfg(target_os = "macos")` in ordinary library builds. No production caller arms them. The inventory hook can delay the whole launch gate if called. Treat them as inert by convention only. The existing `test-support` feature in `ai/Cargo.toml:16–23,88–94` is available to isolate these controls.

### #1 and #4 · Windows launch boundaries

`ai/src/launch/windows.rs:225–312,520–582` accepts a single leading `=` with a nonempty suffix and no further equals sign. This is a structural rule for hidden entries, broader than a drive-letter list. It does not authenticate provenance. Empty names, NULs, ordinary embedded equals signs, a bare `=` and ordinal case-insensitive duplicates fail before native setup. Values can contain equals signs. The sorted UTF-16 replacement remains double terminated. Inheritance supplies a null block.

I compiled a disposable native parent/child probe against the evaluated launch module. The child recovered all five synthetic pairs using `vars_os()`, including `=C:` with an equals sign in its value, `=::`, `=ExitCode`, `=opaque` with an empty value and an ordinary key. Twelve malformed or duplicate inputs returned `InvalidInput`, including `=C:`/`=c:`, hidden and ordinary NUL cases and `path`/`PATH`. [C1](fix-se2-h-c1-windows-1222-1610.md#L13) records 26/26 `cli_delegate` under each of cmd and PowerShell and 26/26 launcher tests. See `cli/tests/cli_delegate.rs:536–571,1139–1200` for grant, ambient-variable, managed override, handle control and 513 status.

`cli/src/extensions.rs:639–692` starts from an empty vector unless granted, replaces the managed data directory and uses inherited stdio and Parent. `cli/src/document.rs:442–465` keeps rrg Hidden, null input and separate captured streams. Neither path changes selected program, quoting, wait or handle policy. `ai/src/launch/windows/native.rs:183–258` validates first, lists only temporary stdio copies and disables inheritance for an empty list. The real-writer, retained-assignment and EOF evidence in E1 still applies.

The shell is separate. `ai/src/exec/windows/transport/encoding.rs:61–110,367` still rejects every `=` in a prepared name. `ai/src/exec/mod.rs:1136–1178` does not generally remove hidden names. SE3 must explicitly handle the source environment under SE0 A7 before pinning the approved map. Feeding raw cmd entries through unchanged can still cause shell refusal. Preserve credential exclusions last.

`python scripts/check-windows-launchers.py` exited 0 here, with 25 reviewed entries, 55 sites and 30 classified by test path. Only the exact `let mut command = Command::new(rrg);` entry changed at lines 152–158. The cfg at `cli/src/document.rs:468` excludes Windows. C1's unreviewed-command control failed as intended. The new Windows helper spawns are confined to tests. The scan covers selected text forms and stale entries. It cannot establish reachability through aliases, macros or dependencies.

### #2 · Windows policy and custody

`W` denotes `ai/src/exec/windows/`. Plan A2 and R2 A1 supersede stale candidate wording in `MAP.md:203–217` and `W/resources.rs:11–25`. One checked `GetPerformanceInfo` snapshot (commit limit minus total, converted from pages) supplies both a **1 GiB** available system commit floor and **min(available / 2, 16 GiB)** with no lower clamp. At equality the ceiling is 512 MiB. Headroom remains advisory. `ActiveProcessLimit` is **256**. No setting, sampling service or new outcome was introduced.

- **Ordering.** W/native.rs:139–182, resources.rs:76–219, supervision.rs:346–575 and lease.rs:486–543 measure after validation and control checks. Measurement or admission failure returns `SpawnFailed` before reservation, job or process. Job configuration follows reservation, before creation, with kill-on-close and both limits. Setup failure rolls back unless cleanup itself leaves a resource to retain. Hidden suspended creation still uses two listed handles. Confirmed assignment and parent child-end closure precede the final cancel/expiry checks and resume (supervision.rs:68–208).
- **Process creation.** [H4c](exp-se2-h4c-native-resource-verification-1222-1355.md#L14) saw two successes and one refusal (1816) at three. E1 observed six members at three with separate consoles. No universal +1 rule follows. I ran the exact gev-ai lib test `exec::windows::tests::resource_verification::genuine_nested_job_grandchildren_and_flag_off_controls` with locked offline Cargo on Windows x64. It passed 1/1. W/tests/support.rs:320–437 makes the child join the inner job **before** creating grandchildren. At ancestor limit four, two started and one failed. The ancestor sample contained four helpers (21396, 17444, 29588, 18768) and conhost 27912. The leader exited 0 with `Complete` and `Reclaimed`. W/tests/resource_verification.rs:492–615 separately assigns a waiting helper and releases it with only kill-on-close and job-memory flags (`0x2200`). The submitted active limit of 3 read back as zero and all three children started. Its launcher and memory ceiling differ from the supervised case. E1 supplies matched native controls. Sample peaks and test assertions such as `peak_active <= 5` apply only to these fixtures.
- **Commit.** W/tests/resources.rs:124–137 and tests/job_limits.rs:301–356 exercise 262,145 available 4 KiB pages. The exact submission is 536,872,960 bytes. Windows read back 536,870,912 before resume, rounded down to whole pages. C1's test substitutes a smaller floor and no cap, which yield the same result here. E1 checked the unchanged defaults. [H4c](exp-se2-h4c-native-resource-verification-1222-1355.md#L16) separately demonstrated refusal of the second 72 MiB allocation under 96 MiB and success for two 32 MiB controls. Denied attempts can raise the recorded peak. Preserve the observed exit, crash or timeout without inferring cause.
- **Settlement.** For an assigned tree, W/lease.rs:825–899,1194–1277 requires a signalled leader, assignment evidence and confirmed zero active members. An unassigned child still requires exact-process cleanup. No console exemption or inferred zero on query failure. The actual protected lease follows unresolved assigned work. A reader-only residual can outlast process proof (W/combined.rs:193–233). [H4c](exp-se2-h4c-native-resource-verification-1222-1355.md#L24) retained the 9-process and 16 MiB limits through a failed query, with exit 17 preserved and later reclamation. Ownership loss cannot guarantee containment. E1's separate retained-job experiment also admitted a second dispatch. Shared admission remains unchanged, so H4 cannot enforce the embedded-host invariant.

### #5 · Desktop evidence

I compared the [desktop record](verify-se2-h2-desktop-1222-2036.md#L13) with all four existing `target/h2a-probes/*.txt` reports on the Windows 11 build 26300 installation. Each contains both stream markers, child exit 0 and `control_event=skipped-shared`. The console Parent case shares window 0x7D03AE. Both Hidden children report no window. GUI Parent has a new console. The GUI cases explicitly report stdin EOF. Child code pages were 65001 and console devices opened. The owner separately observed no extra window except GUI Parent, interactive echo and output, physical Ctrl+C reaching `PROBE_END` and wrapper interruption.

`ai/tests/fixtures/h2a/probe_common.rs:188–211` and `ai/src/launch/windows/console_probe_tests.rs:284–398` support generated Ctrl+Break in private consoles. Plan A1 explicitly accepts this evidence for the initial gate and defers **physical Ctrl+Break routing** and **separate Windows Console Host versus Windows Terminal as default** to subsequent compatibility testing. Neither is established or waived. The keyboard lacked Break. Shell names, installed software, window handles and chosen filenames cannot identify the default host per run. Record the actual host configuration when testing those claims.

### #7 · Reachability and deferred launch work

- `cli/src/ask.rs:61–110,274–287`, `prepare.rs:295–316,499–521`, `setup.rs:162–171` and `prompt.rs:115–128,258–263` place the embedded credential prompt before dispatch. The model picker is a separate return route (`main.rs:315`, `model_picker.rs:557–560`). In crossterm 0.29.0, SIGWINCH during event reading can lead to `tput` on failed size lookup (`event/source/unix/mio.rs:122–132`, `terminal/sys/unix.rs:99–104,269–295`). This spawn is ungated. No production host attaches the shell executor today, including the daemon. C2's description of shell execution under a daemon should not be read as an existing attachment.
- Linux keyring selection (`ai/src/gevcard/policy.rs:503–516`, `keyring.rs:437–464`) reaches keyring 4.2.0, Secret Service and zbus 5.19.0. The session address can select `unixexec` (`address/mod.rs:64–70`, `address/transport/mod.rs:139–142,237–238`, `unixexec.rs:70–81`). This credential transport is outside shell custody. I found no demonstrated overlap or leak. Linux retains atomic pipe creation and lifting plus fail-closed `close_range` on each side of the handshake writer (U:1389–1455,1867–1890). Review credential-host launch safety separately and revisit this transport if that mechanism changes.
- macOS participants share `ai/src/spawn_gate.rs:47–56` across executor pipe creation through parent child-end closure, extension `posix_spawn` and rrg spawn (U:447–548, `cli/src/extensions.rs:735–767`, `document.rs:468–495`). Wait and drain remain outside. General Unix extension forward exclusion remains separate. Daemon management and server routes are distinct from embedded turns (`main.rs:247–252,311–332`). Before co-hosting, address daemon self-start forward exclusion preserving stdio and handshake, Windows detached launch safety, macOS startup and `ps` gate participation (`daemon.rs:1046,1212–1219,1440–1472,1696`). The concurrent daemon log-open refusal remains separate from the R3 harness fix. Its suspected metadata race is unconfirmed. Editor Git (`tui/src/repo.rs:202–214`) has its own process and host gate.

### SE3 handoff and verification boundary

1. **Enforce one live execution across the embedded host, including unresolved custody.** Serialize admission through reservation and retain exclusion until actual safe release. Cover work pending publication, cancellation, transfer, unwind, retained/disposal rows, unknown acquisition, failed or lost ownership, acknowledged and evicted reports. Test races against fresh dispatch. A Session barrier, the 64-charge capacity, a check of `outstanding()` or a snapshot followed by a separate reservation cannot establish this. See `ai/src/exec/custody.rs:527–550,1183–1254,1275–1285,1320–1398`. Future concurrent hosts need aggregate policy across jobs.
2. Retain the concrete owner alongside the trait object. Windows exposes `resources()` and shares a process anchor (W/transport/executor.rs:75–105, registry.rs:19–32). Unix exposes `registry()` but its public wrapper lacks the core's full resource view (U:1090–1144). Review any minimal shared mechanism needed for complete admission and reporting. Never reset custody by recreating an executor.
3. Cancel through `ExecControl` and transfer on Session reset/close. Stop admission and explicitly call bounded `Session::shutdown_executor` on every applicable process exit including error paths before `process::exit` (`cli/src/main.rs:203`, `ai/src/session.rs:2490–2519`). Never invoke Windows executor shutdown per Session or auto-abandon custody. Surface unresolved reports and retained owners via capped stderr and enabled logging. Exit **3** takes precedence without rewriting command or answer outcomes. Test `Drained` and `Outstanding` separately, plus blocked stderr, logging failure and deadline behavior. No unbounded join outside shutdown. Capping reports and ignoring write errors cannot bound application I/O. Report executor latency separately.
4. Recheck all first-party and dependency launches before attachment, including prompt, resize and approval paths. Exclude overlap by construction or ensure gate participation at spawn. Require restricted Windows launches and shared macOS gate participation for reachable sites. Keep any unresolved host disabled.
5. Verify independent SE1-F acceptance and preserve capability freshness. Pin the prepared request, recheck cwd and executable without substitution, require one-shot interactive approval, refuse noninteractive execution and bridge Ctrl+C to turn cancellation. Keep daemon refusal and generation-only `gev -c`. Complete SE0 A7–A11 `execution_start`, `execution_end` and `execution_attempt` recording, redaction, 8 MiB spill bound or compliant omission, aggregate quota, disk and slow-sink degradation, platform tests and real-provider smoke.

E2 changed only this record. Fresh verification was limited to the detector, selected Windows lib case, native launcher probe, scripted Rust check, source comparisons and review of existing records, reports and completed CI logs. I did not rerun other gev-ai or CLI targets, editor or rrg suites, native Linux/macOS binaries, privileged limit changes or desktop interactions. No CI dispatch, release packaging, merge or host enablement. Final full CI and packaging require independent acceptance of the exact corrected revision. Host enablement remains a separate decision.

## Original prompt

```text
Task: SE2-H-E2 — Focused independent reevaluation of combined host-safety corrections.

Follow Flowork.

Fetch origin and verify the current feat/se2-host-safety revision. Record the exact evaluated SHA.

Required ancestry:
- Original evaluated implementation: 26089ccb3db14163f8f28b48e19b93de55514800
- E1 evaluation record: be738cc
- C1 Windows correction: 2ba9677
- C2 macOS correction: f8ca5e3
- Consolidated implementation: 198b51ef20bf5f967e3e78508b71b97f254d5b2c
- H2 desktop evidence record: 0fec8b0

Required references:

Repository:
- tasks/archive/eval-se2-h-e1-host-safety-1222-1429.md
- tasks/archive/fix-se2-h-c1-windows-1222-1610.md
- tasks/archive/fix-se2-h-c2-macos-closure-1222-1634.md
- tasks/archive/verify-se2-h2-desktop-1222-2036.md

External authoritative documents:
- C:/Users/ncode/scripts/gev-docs/context/SE2-H-IMPLEMENTATION-PLAN-PI.md
- C:/Users/ncode/scripts/gev-docs/SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md
- C:/Users/ncode/scripts/gev-docs/SE0-FINAL-AMENDED-SPECIFICATION.md

Read the latest amended versions and record their hashes. Confirm that the owner-approved H2 evidence deferrals, H4 Windows resource policy and Unix resource-protection limitation are present.

Evaluation scope:

1. Reevaluate all seven H-E1 findings against the corrected implementation and amended governing specifications.
2. Inspect C1 environment validation boundaries, legitimate hidden Windows environment entries, prepared shell-environment separation and launcher-detector coverage.
3. Verify H4 approved policy, native creation enforcement versus total membership, page-granular commit enforcement, genuine nested-job and flag-off controls.
4. Inspect C2 descriptor-bound proof, completeness of inventory, allocation-limit sufficiency, targeted duplication, bounded retry/refusal, marking failure, cancellation/deadline recheck and forced-overlap tests.
5. Review dependency launch-path reachability and deferred gate obligations.
6. Verify that H2 evidence limitations are accurately recorded and resolved through explicit specification amendments, not unsupported claims of coverage.
7. Check interactions introduced by consolidation and preserve all existing lifecycle, cleanup and custody contracts.

Native verification reference: GitHub Actions run 51012611206 at ebf2b7c passed both macOS architectures. Earlier ARM64 cancellations were hosted-runner acquisition failures, not test failures.

Use existing evidence where sufficient. Run only targeted local probes necessary to resolve remaining uncertainty. Do not repeat the entire original evaluation.

Return Accept or Not-yet with finding-by-finding dispositions, concrete evidence, remaining blockers and explicit SE3 obligations.

Preserve the distinction between accepting host-safety implementation and enabling hosts. SE3 must enforce the one-live-execution invariant, including unresolved custody, and complete the deferred host lifecycle and launch-path obligations.

No production corrections, full CI dispatch, release packaging, merge or host enablement.

Target 15–25 minutes of active evaluation. Archive the evaluation record, commit and push it to feat/se2-host-safety. Report both the evaluated implementation SHA and evaluation-record commit SHA. Verify the record is remotely accessible before closing.
```
