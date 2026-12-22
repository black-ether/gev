# SE2-H3b-M-R3 — macOS test-harness launch safety (record)

## Report

- **Outcome:** done locally; targeted native verification
  dispatched and pending. Every subprocess creation site in
  `cli/tests/cli_pipes.rs` now spawns through the shared
  launch gate on macOS.
- **What changed:** `cli/tests/cli_pipes.rs` only (plus a
  repetition step and path trigger in the H3b-M verification
  workflow). No production code changed.
- **How:** a small `GateSpawn` trait local to the test file
  wraps `Command`: `spawn_gated` acquires
  `gev_ai::spawn_gate` around the spawn on macOS only and
  releases before any wait/read/drain; `output_gated` and
  `status_gated` split `output()`/`status()` into gated spawn
  + wait with their implicit stdio preserved exactly. All 16
  creation sites converted (13 `spawn()`, 2 `output()`,
  1 `status()`).
- **Verification:** local Linux — test target compiles; the
  concurrent-start test passes 10/10 bounded repetitions; the
  full `cli_pipes` suite passes 68/68. The helper pattern was
  type-checked for `aarch64-apple-darwin` against a mock gate.
  Native run: recorded below, pending at record time. Per
  Codex's R2, no single green run proves the race eliminated;
  none is claimed to.
- **Left over:** the native results; the deferred obligations
  listed below, retained untouched.

## Record

- Agent: Ether.
- Started: 2026-12-22 12:36 +0800. Completed (implementation
  + local verification): 2026-12-22 12:52 +0800.
- Starting revision verified:
  `5712cce5db0f96d7318f02162d8a87a4746fe188` — local HEAD,
  `origin/feat/se2-host-safety`, clean worktree.
- Basis: Codex's SE2-H3b-M-R2 investigation (accepted
  findings: the concurrent daemon startup EOF failure
  predates H3b-M; the descriptor-inheritance mechanism was
  reproduced against baseline and corrected implementation;
  the original failure's exact descriptor owner remains
  unobserved).

## Site accounting (cli/tests/cli_pipes.rs)

Every subprocess creation site in the binary, by original
form (line numbers at the starting revision):

- `spawn()` — 13: `TempHome`-adjacent `spawn_with_stdin`
  (353); `DaemonChild::start_with_env` (1312); six detached/
  session client spawns (2050, 2416, 2559, 2972, 3284, 3426);
  cancel-test active client (3768); follow-up retry attempt
  (3810); `daemon_cmd_env` lifecycle spawn (4228) — the site
  whose six concurrent starts race; busy-test client (4502);
  foreground daemon (4647).
- `output()` — 2: `TempHome::run` (279); fake-rrg control
  (1175).
- `status()` — 1: the fake-rrg rustc build (723).

`daemon_cmd` delegates to `daemon_cmd_env`; `TempHome::run_*`
helpers delegate to `run`/`spawn_with_stdin`. No other
creation forms exist in the file (sweep-verified by grep for
`Command::new`, `.spawn()`, `.output()`, `.status()`).

Stdio preservation: `output()`'s implicit configuration was
established empirically before converting (probe child
reporting `fstat` modes: stdin is a character device even when
the parent's stdin is a pipe → `output()` substitutes null
stdin; stdout/stderr are pipes). `output_gated` therefore sets
null stdin and piped stdout/stderr explicitly, then gated
spawn + `wait_with_output`. Neither `output()` call site
configured stdio of its own, so the explicit set is exact.
`status_gated` is gated spawn + `wait()` (stdio inherited, as
`status()` leaves it). All six concurrent starts, assertions,
deadlines and lifecycle verification are unchanged; nothing
was serialised beyond the spawn instant itself — the gate is
never held across a wait, read, drain or cleanup, and tests
still run in parallel.

Linux and Windows behaviour is unchanged: off macOS the three
helpers reduce to the plain std calls.

## Verification

- Local (Linux, this VM): `cargo test --test cli_pipes
  --no-run` compiles; concurrent test
  `daemon_concurrent_starts_report_success_once` 10/10
  repetitions pass; full suite 68/68, exit 0. (Linux uses
  atomic `pipe2` creation, so these runs guard against
  conversion breakage, not against the Darwin race itself.)
- Helper pattern type-checked standalone for
  `aarch64-apple-darwin` against a mock `spawn_gate` (the full
  test crate cannot be cross-checked here; the `ring` build
  script needs a Darwin C toolchain).
- Native: push of the correction re-fires
  `h3b-macos-verify.yml`, which now also runs the concurrent
  test for 10 bounded repetitions before the full gev-cli
  suite on both runners. Run ID: **recorded in the delivery
  report** (dispatched after this record's first commit, per
  the R1 pattern). Results pending at record time; polling
  stops here. EOF outcomes in that run must be read apart from
  the separately discovered daemon log-opening failure
  (R2 §Separate finding), which this correction does not
  address.

## Deferred obligations (retained, not addressed here)

- Daemon self-start forward descriptor exclusion.
- Daemon and macOS `ps` launch-gate participation.
- Investigation of the concurrent daemon log-opening race.

## Requirements checklist

- [x] R2 report read; accepted findings used as the basis.
- [x] Every macOS-capable creation site in cli_pipes gated
  (accounting above); gate held across spawn only; released
  before waiting/reading/draining/cleanup.
- [x] Implicit stdio preserved for `output()`/`status()`
  conversions (empirically established first).
- [x] Six concurrent starts, assertions, deadlines and
  lifecycle verification preserved; no timeouts raised; no
  global serialisation; Linux/Windows behaviour unchanged.
- [x] Local regression checks run (compilation, 10 bounded
  repetitions, full suite).
- [ ] Targeted native verification on ARM and Intel —
  dispatched; results pending.
- [x] Boundaries respected: test harness only, no
  production changes, no H4, no merge.

## Original prompt (SE2-H3b-M-R3, 2026-12-22)

# SE2-H3b-M-R3 — macOS test-harness launch safety

Agent: Ether

Branch: `feat/se2-host-safety`

Starting revision: `5712cce5db0f96d7318f02162d8a87a4746fe188`

Read Codex's SE2-H3b-M-R2 investigation report before implementation.

## Accepted findings

The concurrent daemon startup EOF failure predates H3b-M. Codex reproduced the descriptor inheritance mechanism against both the baseline and corrected implementation.

The original native failure's exact descriptor owner remains unobserved.

## Implementation

Correct macOS subprocess acquisition in `cli/tests/cli_pipes.rs`.

- Reuse `gev_ai::spawn_gate::acquire()`.
- Cover all macOS-capable subprocess creation sites within this test binary, not just the six concurrent daemon starts.
- Hold the gate across subprocess acquisition and spawn only.
- Release before waiting, reading, draining or cleanup.
- Preserve implicit stdio behavior when converting output() or status() calls.
- Preserve all six concurrent daemon starts, existing assertions, deadlines and lifecycle verification.
- Leave Linux and Windows behavior unchanged.

Use a small shared test helper where appropriate. Avoid a generic subprocess framework.

## Verification

Account for every subprocess creation site in cli_pipes.

Run local regression checks and targeted native macOS verification on ARM and Intel.

Include bounded repetitions of the concurrent startup test and the full parallel cli_pipes suite.

Distinguish EOF failures from the separately discovered daemon log-opening failure.

Do not claim that a single successful rerun proves the race is eliminated.

## Deferred obligations

Retain the following for later work:

- Daemon self-start forward descriptor exclusion.
- Daemon and macOS ps launch-gate participation.
- Investigation of the concurrent daemon log-opening race.

## Boundaries

Test-harness correction only.

No production changes, weakened assertions, increased timeouts, globally serialized tests, H4 work or merge.

Active implementation budget: 10 minutes, excluding compilation and remote verification.

Archive, commit, push and report exact revisions and native run IDs. Stop polling if remote verification remains pending.
