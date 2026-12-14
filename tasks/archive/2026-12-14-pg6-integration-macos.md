# PG6 — Cross-platform integration and the macOS attach-replay failure

Agent: Hermes (DeepSeek-V4.1-flash)
Started: 2026-12-14T12:22:00+08:00
Completed: 2026-12-14T13:05:00+08:00
Base: `332799a` → `cc2d60c` (four native-Windows commits on `pg6-windows`)

## Report

- Outcome: done — the four native-Windows commits are integrated by
  fast-forward, the macOS ARM attach-replay failure is classified with
  evidence as a test assumption and corrected without sleeps, the PG6
  record is reconciled, local verification is green on Windows and Linux,
  and one cross-platform CI run is submitted (queued). Stopped at
  awaiting-evaluation for Hana's E2.
- What changed: `cli/tests/cli_pipes.rs` (the attach-replay test now waits
  for the documented transient refusal with the existing bounded retry, and
  a new deterministic test pins that refusal plus the release);
  `cli/src/daemon.rs` (protocol comment naming the transient refusal — no
  wire or behaviour change); both task records. `origin/cli-daemon-g1`
  fast-forwarded `332799a..9c22713`.
- How: the CI log named the failing line and the frame shape excluded every
  reply but the consumer-slot refusal; PG5's own contract text and the
  repository's `raw_attach_retry` ("retrying while a previous consumer's
  detach is still being processed", used by four other attach tests) show
  the refusal is expected; the race was then reproduced on Linux under CPU
  saturation (10 of 40 runs) and removed by the retry (0 of 40).
- Left over: the CI run is queued and was not polled (AGENTS.md: submit,
  report as pending). The local `cli-daemon-g1` branch in the primary
  worktree is deliberately not fast-forwarded — that tree carries 197
  pre-existing changes I did not make; the command to do it is in the
  close-out. macOS's `ps`-based zombie check and the Windows release/
  installer jobs remain CI's first native execution.
- Binary size: unchanged — this round touches tests and one comment; no
  production code, no dependency.

## Prompt (Jojo, 2026-12-14, verbatim)

> The native Windows investigation is complete on branch `pg6-windows`, based on `332799a`, with final head `cc2d60c`.
>
> Hermes established the B4 root cause through controlled reproduction: disabling L2′ reproduces inherited stdout/stderr pipe handles and the original indefinite drain; restoring L2′ resolves it. All four previously hanging tests now pass natively, the full Windows CLI suite is green, and actual console-closure survival is verified.
>
> Review and integrate the four commits from `pg6-windows`, including the native verification harness and task records.
>
> Then:
>
> 1. Investigate the macOS ARM `daemon_attach_replays_events_after_the_named_sequence` failure from CI run 49131814338. Determine whether this is a consumer-release synchronization defect or a test assumption. Do not simply introduce arbitrary sleeps.
> 2. Preserve the Windows corrections and verification harness.
> 3. Reconcile the PG6 task record with the native Windows evidence.
> 4. Run targeted local verification and submit one final cross-platform CI run.
>
> Stop at awaiting-evaluation for Hana's E2.
>
> No PG7, capability-profile development or gevh integration yet.

## Checklist

- [x] The four Windows commits integrated into the line CI runs from.
  - Where: `origin/cli-daemon-g1`, fast-forward `332799a..9c22713`.
  - Evidence: `git push` output; remote ref read back through the API as
    `9c22713…` (identical to the local head).
- [x] macOS ARM attach-replay failure classified with evidence.
  - Where: I2 below.
  - Evidence: CI job log (panic at `cli_pipes.rs:2121:51`); the three
    `attach_consumer` replies, two excluded by construction; PG5 contract
    text; `raw_attach_retry` precedent; local reproduction 10/40 under
    CPU load.
- [x] Correction made that is principled and pinned by a test.
  - Where: `cli/tests/cli_pipes.rs` (`daemon_attach_replays_events_after_the_named_sequence`,
    new `daemon_attach_refuses_while_a_consumer_is_attached`);
    `cli/src/daemon.rs` protocol comment.
  - Evidence: I3 — post-fix soak 40/40 and 30/30 under the load that failed
    10/40 before; Linux `cli_pipes` 59/59.
- [x] Windows corrections and verification harness preserved.
  - Where: `cli/Cargo.toml`, the bounded runner, `scripts/verify-pg6-windows.py`.
  - Evidence: Windows `cargo test --all` exit 0 (51 s), harness 27/27 at
    this head; the two attach tests are `#[cfg(unix)]`, so the Windows
    target is unchanged at 40 tests.
- [x] PG6 task record reconciled with the native Windows evidence.
  - Where: `tasks/2026-12-13-pg6-daemon-lifecycle.md` (pointer under the old
    Windows-list heading, native Windows round section, this round's
    section, CI reference); `tasks/2026-12-14-pg6-windows-native.md`
    (forward note).
- [x] Targeted local verification run (Windows native + Linux).
  - Where: I5 below.
- [x] One cross-platform CI run submitted.
  - Evidence: run 49214536521 on `9c22713` (queued at submission).
- [x] No PG7 / capability profiles / gevh work.

## Log

### I1 — Integration of the four native-Windows commits

Reviewed before integrating (self-review of work already on the branch):

| commit | change | blast radius |
|---|---|---|
| `3d2e8d3` | `cli/Cargo.toml`: `Win32_System_Console` feature | Windows-only build metadata; no new crate (0.61.2 already resolved); non-Windows builds unaffected |
| `de81a74` | `cli/tests/cli_pipes.rs`: bounded capture-pipe drain in the lifecycle test runner | test-only; converts the defect into a 10 s failure |
| `15462d0` | task records + `scripts/verify-pg6-windows.py` | documentation and a verification harness; ships in no binary |
| `cc2d60c` | `MAP.md` entry for the harness | documentation |

Checks done: no protocol change (v7 untouched); no production behaviour
change; dependency boundary untouched (windows-sys feature only, no new
resolved crate); release `--locked` build clean; Windows suite green;
`cargo tree` boundary step needs no change because no crate was added.

Integration mechanics: `origin/cli-daemon-g1` is exactly the PG6 base
`332799a`, and the four commits sit on top of it with nothing behind
(`git rev-list --count cli-daemon-g1..cc2d60c` = 4, `…cc2d60c..cli-daemon-g1`
= 0), so integration onto that line is a pure fast-forward — no merge
commit, no rewrite.

The **local** `cli-daemon-g1` branch could not be fast-forwarded: its
working tree (the primary worktree, `C:/Users/ncode/scripts/gev`) carries
197 pre-existing changes I did not make (deletions across `bench/` and
`docs/`, an untracked `REPOMAP.md`) and sits at `9f23ca1`, far behind the
base. Touching that tree would overwrite someone else's work, so the
integration lands on the remote line CI runs from (a fast-forward push)
and the local branch is left untouched; the command to bring it forward
once that tree is clean is recorded in the close-out.

### I2 — The macOS ARM attach-replay failure: what it was

Evidence from CI run 49131814338, job `test (macos-15)` (id
151136413792), 2026-12-13T16:10:56Z:

```
test daemon_attach_replays_events_after_the_named_sequence ... FAILED
thread 'daemon_attach_replays_events_after_the_named_sequence' (38479)
  panicked at tests/cli_pipes.rs:2121:51:
called `Option::unwrap()` on a `None` value
test result: FAILED. 56 passed; 1 failed; ... finished in 16.54s
```

`cli_pipes.rs:2121` was `sequences.push(frame["sequence"].as_u64().unwrap())`
— the first frame read after the re-attach request carried no `sequence`.
Exactly three replies can arrive there (all in `attach_consumer`,
`cli/src/daemon.rs`): "no detached execution … (unknown, collected, or
expired)", "sequence N is beyond the end of execution …", and
"execution … already has an attached consumer". Two are excluded by
construction:

- **Collected** requires the state's `acked` flag, which only the
  watcher sets when it reads a `{ "version": 7, "collect": "<turn>" }`
  frame from that consumer. The test's first consumer never sends one
  (it drops the socket), and collection happens only in the pump's
  `completed && acked` branch. So the record cannot have been removed.
- **Beyond the end** cannot apply: the test had just read sequences 1
  and 2 from that same record, and buffered frames are never trimmed
  (only expiry drops the whole record), so `after_sequence: 2` is
  within the buffer.

What remains is the consumer-slot refusal, and it is *correct service*:
PG5's contract states "at most one consumer is attached at a time;
attaching while one is attached … is refused", and the daemon can only
know the previous consumer left by reading the end of that connection —
an event that is asynchronous with respect to the client's `close`.
The repository already encodes that as expected behaviour:
`raw_attach_retry` exists with the docstring "retrying while a previous
consumer's detach is still being processed" and is used by the four
other attach tests; the failing test was the only one that attached
once, unguarded, immediately after `drop()`.

**Reproduced locally** (Linux x86-64, WSL Debian, cargo 1.98.1): the
test passes 20/20 on an idle machine, and under CPU saturation (24 busy
loops on 12 cores) 10 of 40 runs failed with the identical panic at the
identical line. The failure is therefore a load-sensitive race in the
test, not a macOS-specific daemon defect.

**Classification: a test assumption, not a consumer-release
synchronization defect.** The daemon's answer is the documented
transient admission reply; no event is lost, nothing is cancelled, and
the record stays available — the corrected test re-attaches, resumes at
sequence 3 and reaches `Released`.

### I3 — Correction (no arbitrary sleeps)

- `daemon_attach_replays_events_after_the_named_sequence` now attaches
  through the existing `raw_attach_retry`: the retry is gated on the
  specific "already has an attached consumer" refusal and bounded by its
  10 s deadline, so it waits for an observable state transition rather
  than sleeping. Its frame reads now panic with the offending frame
  ("the attach reply is not an event frame: …") instead of a bare
  `Option::unwrap`, so a future failure names its cause.
- New deterministic test
  `daemon_attach_refuses_while_a_consumer_is_attached` pins both halves
  of the contract: the refusal while the first consumer is *provably*
  still open (no race — that connection is not dropped yet), and the
  release of the slot after it closes, replaying from sequence 1.
- `cli/src/daemon.rs` protocol text now states that a client which
  closes its consumer and attaches straight away may meet that refusal
  once, that it is a transient admission answer and never a lost event,
  and that such a client retries within its own bound. Comment-only; the
  wire and behaviour are unchanged.

Evidence:

| check | before | after |
|---|---|---|
| replay test, 24 busy loops / 12 cores, 40 runs | 10 failed | 40 passed |
| new contract test, same load, 30 runs | (test absent) | 30 passed |
| Linux `cli_pipes` target | 58 passed | 59 passed |
| Windows `cli_pipes` target | 40 passed | 40 passed (the two attach tests are `#[cfg(unix)]`) |

### I4 — PG6 task record reconciled with the native Windows evidence

`tasks/2026-12-13-pg6-daemon-lifecycle.md` gained a pointer under the
old "Remaining Windows verification requirements (for Codex's native
run)" heading and, at its end, the native Windows round section: B4's
root cause with the A/B evidence, the compile fix, the runner bound,
the eight Stage 3 behaviours verified natively (console closure
included), Windows suite and release numbers, and the residual limits
(stdio-only handle hygiene; macOS `ps` path unexecuted). The E1 B4
finding is recorded as resolved by that section rather than edited, so
Hana's original text stands.

### I5 — Targeted local verification, integration and CI

Windows (native, MSVC, this head):

- `cargo test --all` in `cli/`: exit 0, 51 s wall — bin 154 passed + 2
  ignored, `cli_pipes` 40, `cli_ask` 11, `cli_command` 11,
  `cli_delegate` 25, `cli_model` 4, `cli_recovery` 1, `cli_setup` 3,
  plus the trailing target (3). No failures.
- `python scripts/verify-pg6-windows.py`: 27/27 checks passed; no
  processes left behind.
- `cargo check --all-targets`: clean (the Unix-only tests parse but are not
  compiled on Windows).

Linux (WSL Debian, x86-64, cargo 1.98.1, separate target dir; source
exported from this head, the two changed files copied in):

- `cargo test --all` in `cli/`: exit 0 — bin 155 passed + 2 ignored
  (312 s: the update tests), `cli_ask` 11, `cli_command` 13,
  `cli_delegate` 27, `cli_model` 4, `cli_pipes` 59 (58 + the new test),
  `cli_recovery` 1, `cli_setup` 3.
- Soak, 24 busy loops on 12 cores: replay test 0/40 failures after the
  fix (10/40 before); new contract test 30/30.

Integration and CI:

- `git push origin pg6-windows:refs/heads/cli-daemon-g1` —
  `332799a..9c22713` (fast-forward, no force, no merge commit). The remote
  ref was read back through the API and matches the local head.
- CI run **49214536521** (`https://github.com/black-ether/gev/actions/runs/49214536521`),
  submitted and left queued — not polled, per AGENTS.md.

Bringing the local branch forward when the primary tree is clean:

```
cd C:/Users/ncode/scripts/gev
git switch cli-daemon-g1 && git merge --ff-only 9c22713
```

(It was left alone because that worktree holds 197 changes — deletions
across `bench/` and `docs/` and an untracked `REPOMAP.md` — that this round
did not make and must not overwrite.)

Status: **awaiting evaluation** (Hana's E2). No PG7, no capability
profiles, no gevh integration.
