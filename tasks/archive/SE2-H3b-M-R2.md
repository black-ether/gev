# SE2-H3b-M-R2 — macOS concurrent daemon startup EOF

Investigation only · 2026-12-22 · Awaiting review

**Finding.** The failure predates H3b-M. The strongest explanation is a race in the macOS test harness. One launch can inherit another launch's temporarily unprotected stdout writer. The winning launcher can pass that extra descriptor to its long-lived daemon even though the daemon correctly redirects stdout and stderr. The loser then exits with status 1 while its reader still waits for EOF.

The same failure occurred on native ARM before H3, and a controlled Linux experiment traced the entire chain on both sides of H3b-M. **The specific writer owner in the failed ARM run remains unobserved.** The original job did not record pipe identities. Treat this as high-confidence attribution, with a separate production hardening obligation.

## Revision check

The live `feat/se2-host-safety` branch matched `5712cce5db0f96d7318f02162d8a87a4746fe188`. Its parent is the exact CI checkout `80e8d584bf4097c85bc90f8b02269387be9c6101`. The only change since the tested revision is the R1 archive record.

The local branch had the right name and a clean tree but pointed to `8eaf782`. Its cached origin ref was `e963971`, also the merge base. Relative to the live branch it had one local-only documentation commit and lacked 13 commits. I fetched the objects without moving refs and used isolated exports on WSL ext4. The existing Windows and WSL checkouts were left in place.

## Native evidence

I reviewed the [complete ARM job log](https://github.com/black-ether/gev/actions/runs/50956537681/job/157308514382) from attempt 1. The runner was macOS 15 ARM64 with Rust 1.100.1. The H3b-M suite passed 12/12, including its delayed-EOF control. Executor, extension and rrg checks passed. Only `cli_pipes` failed, 66/67. [Intel](https://github.com/black-ether/gev/actions/runs/50956537681/job/157308513831) passed 67/67.

- Six start commands ran. Five finished both drains in 151–245 ms, one with status 0 and four with status 1. The daemon log contained one ready message and five lock refusals.
- Thread 28346 had already observed `Some(1)` when the stdout receive failed at `cli/tests/cli_pipes.rs:4284`. The join panic at line 4681 followed. The test never reached its status/stop calls. Runner cleanup terminated a surviving `gev` PID 7175. Its descriptors and role were not logged.
- The harness receives stdout first. It maps both timeout and channel disconnection to the same Windows-specific message and discards read errors. The timing fits the 10-second watchdog. The message alone cannot identify a writer, prove inheritance or establish stderr completion. The missing loser's stderr was never asserted.

The [earlier ARM failure](https://github.com/black-ether/gev/actions/runs/50762451282/job/156644957815) at ancestor `a24c9c5` used the same Rust version and had the same six starts, five completions, status-1 stdout timeout, one ready, five refusals and an orphan `gev`. The [same-SHA retry](https://github.com/black-ether/gev/actions/runs/50762451282/job/156658407901) passed. The earlier line numbers 4081/4478 shifted by 203 lines of unrelated Windows fixture additions.

The immediate pre-H3b-M baseline is `1bc90ba`. Git blob IDs match `80e8d58` for `cli/tests/cli_pipes.rs` (`b8e48fe`), `cli/src/daemon.rs` (`c1df7b3`) and `cli/src/daemon/unix.rs` (`837fd06`). H3b-M changed the executor and added gates for extensions and rrg. R1 restored rrg's two captures. This test also passed at `c4318f9` on [ARM](https://github.com/black-ether/gev/actions/runs/50951973676/job/157293333437) and [Intel](https://github.com/black-ether/gev/actions/runs/50951973676/job/157293333067) while the separate rrg failures were present. No evidence implicates H3b-M as the origin. Scheduling effects cannot be quantified.

## Where the writer can survive

1. **Harness.** [Six scoped threads](https://github.com/black-ether/gev/blob/80e8d58/cli/tests/cli_pipes.rs#L4673-L4700) share one fresh home. Each [lifecycle launch](https://github.com/black-ether/gev/blob/80e8d58/cli/tests/cli_pipes.rs#L4196-L4308) requests null stdin and two pipes. No gate covers `cmd.spawn()` at line 4228. The harness keeps readers, drops the child ends through std, starts two reader threads and polls the direct child for up to 30 s. Each reader sends after `read_to_end` returns. The separate 10 s receive bound starts after child exit. DONE follows both drains and joins.
2. **Crossing between siblings.** Rust [sets up stdio](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/process/unix/common.rs#L358-L439) inside spawn. Darwin uses [plain pipe creation followed by two marks](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/pipe/unix.rs#L8-L39), reader first and writer last. This Rust version uses [ioctl FIOCLEX on Darwin](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/fd/unix.rs#L561-L587). Linux normally uses atomic `pipe2(O_CLOEXEC)`. If B spawns before A's writer is marked, B can inherit it at fd ≥3 alongside B's own stdio. Rust's [spawn file actions and flags](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/process/unix/unix.rs#L708-L785) map standard descriptors without requesting Darwin's close-by-default mode. A later mark or close in the harness cannot revoke B's copy.
3. **Self-start.** [Daemon startup](https://github.com/black-ether/gev/blob/80e8d58/cli/src/daemon.rs#L1320-L1547) queries the control endpoint, opens the append log, clones it and spawns the current executable with `--serve-ai`. The Unix `pre_exec` callback forces [fork/exec](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/process/unix/unix.rs#L456-L478). Rust replaces 0/1/2 with null/log/log before `setsid()`. Its own exec-error pipe closes on successful exec. Neither redirection nor session creation closes unrelated inheritable fd ≥3. The executor's [descriptor sweep](https://github.com/black-ether/gev/blob/80e8d58/ai/src/exec/unix.rs#L2038-L2101) runs on a different path.
4. **Lifetime.** The [endpoint lock](https://github.com/black-ether/gev/blob/80e8d58/cli/src/daemon/unix.rs#L114-L159) admits one server. Losers exit or are killed and reaped. The successful launcher confirms PID and instance, prints success and exits. Its server keeps accepting requests. If it holds A's writer, A's own exit closes fd 1 but leaves the pipe writable. The test waits for A's reader before it will stop the server. A leaked read end alone would not explain this.
5. **Auxiliary launches.** The [macOS process check](https://github.com/black-ether/gev/blob/80e8d58/cli/src/daemon.rs#L1012-L1058) uses signal 0 then synchronous `/bin/ps ... .output()` for an existing PID. Startup can reach it on stale metadata or failure cleanup. A fresh home has no initial metadata. No log establishes a ps launch, and a completed synchronous ps cannot retain a writer after its caller exits. [CLI routing](https://github.com/black-ether/gev/blob/80e8d58/cli/src/main.rs#L239-L328) takes neither the extension nor document path. Other parallel harness tests can still launch foreground servers (1312, 4647), clients, ordinary `output()` commands (279) or a fixture compiler (723). Another long-lived child remains a possible holder. Separate processes do not share the [launch mutex](https://github.com/black-ether/gev/blob/80e8d58/ai/src/spawn_gate.rs).

Native H3a-M probes at `538c57f` independently measured captures with an artificially widened 2 ms window on [ARM](https://github.com/black-ether/gev/actions/runs/50944224127/job/157267586458) and [Intel](https://github.com/black-ether/gev/actions/runs/50944224127/job/157267586930). The counts were 236/300 and 196/300 ungated, 0/200 each gated. A separate inherited-writer control delayed EOF by about a second. The probes establish Darwin behavior. They cannot identify this test's writer or estimate its failure rate.

## Bounded local experiments

Debian 13, WSL2 Linux 6.6.87.2, Rust 1.98.1. Each revision was built independently with locked, offline Cargo dependencies. The selection was `cargo test --test cli_pipes daemon_concurrent_starts_report_success_once -- --exact` from `cli/`, then direct runs of that test binary. Assertions and deadlines stayed intact.

| Experiment | Result |
|---|---|
| Ordinary Linux | Baseline passed once. R1 passed the initial run and 13 repeats. Repeat 14 failed a different assertion, ending the bounded loop. No ordinary EOF timeout. |
| Simulated non-atomic creation | A temporary preload shim exposed only the first harness pipe writer for 3 ms before setting CLOEXEC. Both revisions failed at 4284 then 4681 with status 1, five DONEs and the same stdout watchdog. Baseline took 10.13 s, R1 10.17 s. |
| Same delay with atomic CLOEXEC | Both passed. The selected pipe appeared only as the intended child's stdout across the traced execs. |
| Release test on R1 | With a 5 ms exposure, stopping the identified server after the five DONEs released the reader. The test advanced to line 4697 and failed the expected running-status check because the probe had stopped the daemon. |
| Simulated harness gate on R1 | A scratch mutex from first pipe creation through the return of `posix_spawnp` with the 3 ms exposure prevented extra pipe copies and EOF stalls in 6/6 runs. Five passed. One hit the distinct log-path refusal. |

The shim recorded PID, parent, descriptor, flags and pipe inode at exec. Live `/proc` checks matched the harness reader to the server writer after direct commands exited.

| Revision | Harness reader | Loser's stdout | Sibling carrying extra writer | Ready server holding writer |
|---|---|---|---|---|
| `1bc90ba` | PID 3950 fd 3, pipe 22243 | PID 3973 fd 1 | PID 3961 fd 5 | PID 3974 fd 5 |
| `80e8d58` | PID 247 fd 9, pipe 19783 | PID 270 fd 1 | PID 257 fd 10 | PID 274 fd 10 |

Both servers had 0 on null and 1/2 on the log. This proves the two-hop mechanism under injection on Linux. It supplies no native PID attribution. Probe daemons and isolated build trees were cleaned up.

**Separate finding.** The two Linux failures at line 4689 reached the loser-message assertion after draining. A loser said the daemon log could not be opened. [Lines 1373–1391](https://github.com/black-ether/gev/blob/80e8d58/cli/src/daemon.rs#L1373-L1391) permit a missing file on the first metadata lookup to appear before the symlink lookup when a competitor creates it. That interleaving is plausible but was not syscall-traced. Track separately. It cannot explain a held stdout writer.

## Review recommendation and native follow-up

**H3 test scope.** The smallest correction for the six-way race is a macOS-only guard using `gev_ai::spawn_gate::acquire()` around the entire `cmd.spawn()` at line 4228. Release immediately on return, before reading, waiting, draining or cleanup. Keep six concurrent commands, all refusal checks, EOF deadlines and status/stop verification. Serializing only these six spawns leaves parallel tests in the same process exposed. For full-suite protection, use the same short launch helper at the other macOS-capable `cli_pipes` spawns, including the foreground servers. Preserve implicit stdio when splitting `output()` or `status()` into spawn and wait. A one-site fix can claim only sibling coverage.

**Later host gate.** The [H3b-M scope record](https://github.com/black-ether/gev/blob/5712cce/tasks/archive/impl-se2-h3b-m-macos-descriptor-inheritance-1222-1003.md) defers daemon self-start and macOS ps participation until host enablement. A mutex inside each already launched CLI cannot protect the harness or discard an existing inherited writer. Separately review excluding unrelated descriptors at daemon exec while preserving the std error handshake. No production change is justified here solely by this failure.

**Dispatch.** Requested a single rerun of the failed ARM job. [Attempt 2, job 157358030404](https://github.com/black-ether/gev/actions/runs/50956537681/job/157358030404) was in progress at the one dispatch check, verified at `80e8d58`. The existing workflow runs the original suites and has no single-test or tracing input. No continuous polling. A green rerun cannot establish resolution.

**Targeted native check for review.** On ARM first, build the exact test with `cargo test --locked --test cli_pipes --no-run` in `cli/`. Run the resulting binary with `--exact daemon_concurrent_starts_report_success_once --nocapture` up to 20 times per revision, stopping at first failure. Use a private `GEV_TMP_DIR` and an external observer. If five DONEs persist for one second, capture the stage log, metadata PID, process tree and `lsof -nP` pipe endpoints for the harness, launchers and all fixture servers **before** the 10 s watchdog. Match pipe peers and access modes across processes, not fd numbers. If peer data is unavailable, use Darwin libproc pipe information in a diagnostic run. Clean up only identified fixture servers. Repeat with full parallel `cli_pipes` and Intel for any proposed correction. This instrumented check remains outstanding.

No production, test, workflow or timeout edits. No commit or H4 work.
