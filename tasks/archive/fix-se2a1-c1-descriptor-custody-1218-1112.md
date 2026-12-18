# SE2a.1-C1 — Descriptor Isolation and Unwind Custody

- Agent: Ether
- Started: 2026-12-18 11:12:21 +0800
- Completed: (pending)
- Branch: `se2a1-c1-descriptor-custody`, base `00997d2106824790944ec7fc305e98e30d2524e6` (DEV-OPT-1 consolidation; production baseline unchanged from evaluated `aba5c8e4f3ac9afaa24ab44d0a6ed2b6b98d8c93`, docs tail `2c8a93c`).

## Report

(pending — filled at completion)

## Original prompt (condensed assignment, SE2a.1-C1)

Correct the two demonstrated SE2a.1 blockers from the Ether and Hana forensic evaluations, retaining the raw fork/execve supervisor (no std::process::Command replacement):

- B1 descriptor isolation: atomic CLOEXEC creation on Linux (pipe2, F_DUPFD_CLOEXEC), nonblocking only on supervisor read ends, macOS serialisation of descriptor creation/fork without ever acquiring the parent mutex in the child; document the residual host-wide window; concurrent regression coverage (clean-exit classification, no foreign descriptors, no output contamination, cleanup/reclamation, blocking child output preserved).
- B2 unwind custody: a panicking output consumer must not abandon the owned process/group; cleanup must not re-invoke the panicking consumer; never signal after reaping/ownership loss; no unconditional blocking waitpid in a destructor; unconfirmed reclamation is retained or explicitly transferred; honest outcomes. Test panic during normal collection and during cleanup/final drain; verify leader + descendant termination, reaping, descriptor reclamation.
- Small corrections: reject invalid/overflowing timeouts instead of silently disabling the deadline; validate complete handshake records before classifying SpawnFailed; document the bounded/nonblocking consumer requirement.
- Incorporate DEV-OPT-1 (`00997d2`): use targeted CI (`gh workflow run test.yml --ref <branch> -f scope=unix-dev`) during correction; dispatch `scope=full` once on the final acceptance candidate.
- Constraints: no Session/collector/redaction redesign, no new crates, no SE2a.2/SE2a.3, no Windows executor, no host enablement. SE2a.1 remains awaiting Hana's independent evaluation after this correction.

## Requirements checklist

- [ ] Reproduce B1/B2 at the pinned baseline with the independent probes
- [ ] B1 Linux atomic CLOEXEC + F_DUPFD_CLOEXEC; macOS creation/fork serialisation; residual window documented
- [ ] B1 concurrent regression coverage in the unix-dev CI targets
- [ ] B2 unwind custody guard; panic tests (normal + cleanup/final-drain); termination/reaping/fd verification
- [ ] Timeout overflow rejection; handshake record validation; consumer-requirement documentation
- [ ] Targeted Unix tests + repeated concurrency stress, persistent cache
- [ ] Affected AI regressions once on the consolidated correction
- [ ] Targeted CI (scope=unix-dev); scope=full once on the final candidate
