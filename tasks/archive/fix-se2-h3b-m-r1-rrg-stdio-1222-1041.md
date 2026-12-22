# SE2-H3b-M-R1 — macOS rrg Stdio Regression (fix record)

## Report

- **Outcome:** done locally; native re-verification
  dispatched and pending. The regression is fixed and the six
  affected tests pass through the production path on Linux
  (the same non-Windows code); ARM/Intel confirmation is the
  dispatched run below.
- **What changed:** one function, `run_rrg_process`
  (non-Windows) in `cli/src/document.rs`: the spawned rrg
  command now explicitly configures piped stdout and piped
  stderr alongside the existing null stdin.
- **How:** root cause below; the gate span, argument set,
  environment, cwd, concurrent draining (`wait_with_output`)
  and error classification are unchanged.
- **Verification:** the six previously failing tests reproduce
  pre-fix on Linux (0/6, exit 101) and pass post-fix (6/6,
  exit 0); the full local `cli_pipes` suite passes 68/68;
  `cargo check` clean. Native: run recorded below, pending at
  record time.
- **Left over:** the native run's results, which belong to
  the review.

## Record

- Agent: Ether.
- Started: 2026-12-22 10:41 +0800. Completed (fix + local
  verification): 2026-12-22 10:47 +0800.
- Starting revision verified: `b10bc4bbc6cc5b60bdd9cfffdf905b08ddd2e62b`
  — local HEAD, `origin/feat/se2-host-safety`, clean worktree.

## Previous failures

Native run `50951973676` (H3b-M verification at `c4318f9`)
completed on both macOS runners: gev-ai unit tests, the
H3b-M production-path tests and the Unix regression suites
passed; the gev-cli suite failed the same six `cli_pipes`
tests on both (61 passed, 6 failed per runner; Intel job
`157293333067`, ARM job `157293333437`):

- `daemon_reuses_gev_with_identical_snapshot_requests_and_logs`
- `file_context_serves_outline_and_need_from_the_snapshot`
- `rrg_malformed_output_degrades_with_its_own_note`
- `the_folded_policy_references_the_document_without_source`
- `the_full_policy_attaches_the_outline_and_the_source`
- `rrg_outline_captures_drains_stderr_and_preserves_cwd_and_selection`

with rrg outline JSON and malformed output visible directly
in the CLI's stdout in the job logs.

Why local verification missed them: the local gev-cli run
used cargo's default fail-fast — the `--bin gev` suite failed
first (the two /tmp-tmpfs ENOSPC update tests) and the
`cli_pipes` target never ran. The local log contains zero
`cli_pipes` lines; that gap is recorded here so the earlier
"166 passed" figure is not misread as covering this suite.

## Confirmed root cause

H3b-M replaced `Command::output()` with `spawn()` +
`wait_with_output()` in the non-Windows `run_rrg_process` to
scope the launch gate to the spawn. `output()` implicitly
configures piped stdout and stderr; `spawn()` inherits them
unless explicitly configured. The migration carried over only
`.stdin(Stdio::null())`, so the rrg child inherited the CLI's
own stdout/stderr — its outline JSON and diagnostics leaked
into the CLI's output — and `wait_with_output()` captured
nothing, so every outline-dependent path degraded. Confirmed
three ways: the pre-H3b-M source at `1bc90ba`
(`.stdin(Stdio::null()).output()`), the current source, and
the exact six tests failing pre-fix / passing post-fix on
Linux through the same non-Windows code path.

## Correction

`cli/src/document.rs`, `run_rrg_process` (non-Windows): add

```rust
.stdout(Stdio::piped())
.stderr(Stdio::piped())
```

to the existing builder (with a comment naming this
correction), restoring exactly the stdio configuration
`output()` provided: null stdin, separate piped stdout and
stderr, concurrently drained by `wait_with_output()`. The
gate is still acquired around `spawn()` only and released
before the wait. No descriptor-closure or gate changes; the
failing tests were not modified.

## Verification

- Pre-fix reproduction (Linux, this VM): the six named tests,
  0 passed / 6 failed, runner exit 101 (`/tmp/r1_prefix.log`
  at run time).
- Post-fix (Linux): the six named tests 6/6, exit 0; full
  `cli_pipes` suite 68/68, exit 0; `cargo check` clean.
- Native: the fix commit's push re-fired
  `h3b-macos-verify.yml` (its path trigger includes
  `cli/src/document.rs`). Corrected revision `80e8d58`; run
  ID **`50956537681`**, in progress when recorded. Results
  pending at record time; polling stops here per the
  assignment.

## Requirements checklist

- [x] Starting revision, remote and clean worktree verified.
- [x] Root cause verified against the pre-H3b-M
  implementation, not merely hypothesised.
- [x] Stdio explicitly configured (null stdin, piped
  stdout/stderr); gate span and all preserved behaviours
  intact; tests not weakened; gate not reverted.
- [x] Affected local checks run (reproduction + post-fix +
  full suite).
- [ ] Native targeted verification on ARM and Intel —
  dispatched at the corrected revision; results pending.
- [x] Boundaries respected: no closure changes, no gate
  redesign, no unrelated refactoring, no H4, no merge.

## Original prompt (SE2-H3b-M-R1, 2026-12-22)

# SE2-H3b-M-R1 — macOS rrg Stdio Regression

Agent: Ether

Use a fresh session.

Repository: gev

Branch: `feat/se2-host-safety`

Required starting revision: full SHA corresponding to `b10bc4b`.

## Evidence

Native verification run `50951973676` completed on both macOS ARM and Intel.

Both passed:

- gev-ai unit tests.
- H3b-M production-path tests.
- Unix executor regression suites.

Both failed the same six cli_pipes tests, with 61 passed and 6 failed.

Native job IDs:

- Intel: `157293333067`
- ARM: `157293333437`

Failed tests:

- daemon_reuses_gev_with_identical_snapshot_requests_and_logs
- file_context_serves_outline_and_need_from_the_snapshot
- rrg_malformed_output_degrades_with_its_own_note
- the_folded_policy_references_the_document_without_source
- the_full_policy_attaches_the_outline_and_the_source
- rrg_outline_captures_drains_stderr_and_preserves_cwd_and_selection

The logs show rrg outline JSON and malformed output leaking directly into CLI stdout.

## Investigation and correction

Inspect the macOS rrg launch migration in cli/src/document.rs.

The leading hypothesis is that replacing Command::output() with spawn() + wait_with_output() changed implicit standard-handle defaults.

Verify against the pre-H3b-M implementation.

If confirmed, explicitly configure null stdin and separate piped stdout/stderr before spawning.

Preserve:

- Existing executable selection, arguments, environment and cwd.
- Concurrent stdout/stderr draining.
- Existing error classification.
- Shared gate acquisition around spawn only.
- Gate release before wait_with_output.

Do not revert the shared gate or weaken the failing tests.

## Verification

Run the affected local checks.

Dispatch targeted macOS verification on ARM and Intel for the corrected revision.

Reuse the existing H3b-M workflow. No full project CI or packaging matrix.

Record the previous failures, confirmed root cause, exact correction, tested revision and new run ID.

If native results remain pending, stop polling and report the checkpoint honestly.

## Boundaries

- No descriptor closure algorithm changes.
- No launch gate redesign.
- No unrelated refactoring.
- No H4 implementation.
- No merge.

Archive, commit and push. Stop awaiting review.
