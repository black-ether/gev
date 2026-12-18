# SE2 Storage Integration — B1–B3 Corrections

- Agent: Ether
- Started: 2026-12-18 18:08 +0800
- Completed: (pending)
- Branch: `se2-storage-integration`, baseline (evaluated revision) `30a6ce43b4e423a2a4d20d841ac506d94278101b` (M2a temp consolidation `0b60a3c` merged with shell-execution at `ca23581`).

## Report

(pending — filled at completion)

## Original prompt (condensed assignment)

Hana returned NOT-YET on the SE2 storage integration with three narrow storage findings (the accepted SE2a.1 executor is unchanged and its lifecycle regressions passed). Correct, following AGENTS.md, without modifying the accepted executor, expanding into SE2a.3, or merging into shell-execution:

- B1 — Private Unix storage: gev-owned recording directories and temporary artifact directories are created with mode 0700; recording events, payload sidecars and runtime document snapshots with mode 0600. Preserve explicitly configured recording-directory locations; do not chmod pre-existing user-selected directories. Add Unix permission regression coverage under umask 022.
- B2 — Remove the predictable `<os-temp>/gev-tmp` fallback from `ai/src/temp.rs`, `src/test_temp.rs`, `tests/cli.rs`. When neither a usable home nor an explicit scratch-root override resolves, fail allocation explicitly. Preserve the existing graceful degradation for runtime document snapshots. Add regression coverage for missing-home behaviour and the reproduced symlink scenario.
- B3 — Move the fdlist, escapee and unwind test artifacts in `ai/tests/se2a1_unix.rs` and `ai/tests/se2a1_unix_reclamation.rs` into the owned test hierarchy; preserve helper reuse and regression behaviour; clean up where practical and report deliberately retained process-lifetime artifacts. Correct the inaccurate exception statement in the M2a task record (`tasks/archive/feat-temp-consolidation-1218-1630.md`).
- Small related corrections: resolve relative scratch paths to absolute paths at allocation (cleanup survives working-directory changes); treat whitespace-only `GEV_TMP_DIR` as unset. Leave the remaining non-blocking observations as recorded debt. Preserve the mandatory SE2a.3 obligations, including the pending child-environment treatment of `GEV_TMP_DIR`.
- Verification: focused correction tests + affected SE2a.1 regression suites; targeted Unix lane during development; full CI once on the corrected exact revision for Hana's independent evaluation. Report the stale architecture-document statement without editing permanent documentation. Commit and push the corrective candidate to `se2-storage-integration`; update the task record.

## Requirements checklist

- [ ] B1: 0700 creation for gev-owned recording + temporary artifact directories; 0600 for recording events, payload sidecars, runtime snapshots (creation-time modes only, no chmod of pre-existing dirs); umask 022 regression coverage
- [ ] B2: gev-tmp fallback removed from the three named files; explicit allocation failure with no home/override; snapshot graceful degradation preserved; missing-home + symlink regression coverage
- [ ] B3: fdlist/escapee/unwind artifacts under the owned test hierarchy; retained process-lifetime artifacts reported; M2a record exception statement corrected
- [ ] Small: relative scratch paths absolutized at allocation; whitespace-only GEV_TMP_DIR treated as unset
- [ ] Focused tests + SE2a.1 regression suites; targeted CI; full CI once on the final candidate
- [ ] Stale architecture-document statement reported (not edited)
