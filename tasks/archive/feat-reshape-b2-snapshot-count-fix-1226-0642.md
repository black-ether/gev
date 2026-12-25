Agent: Ether
Start time: 2026-12-26 06:42 +0800
End time: 2026-12-26 06:47 +0800

- Outcome: done — test-only fix for the one failure in the consolidated full CI run at `869a677` (run 51856281935, 11/12 jobs green). No production code changed.

## What failed

`test (macos-15)`, gev-ai step: `se1_b2_credential_shaped_output_is_raw_across_session_surfaces` panicked at `ai/tests/se1_shell.rs:2340` — `assert_eq!(snaps.len(), 2)` with left 1, right 2. All raw-content assertions in the test passed; the same test passed on macos-15-intel in the same run.

## Why

The executor-side progress sink is a latest-wins mailbox (`ai/src/session.rs`): `progress()` overwrites a single slot and the Session drains it at poll boundaries. Two progress emissions between drains deliver one snapshot, so the delivered count depends on thread interleaving. The exact-count assertion predates R4 (identical assertion and setup at `c9b3e25`); R4 changed what snapshots contain, not how many arrive. The mailbox behaviour is by design and is unchanged.

## What changed

- `ai/tests/se1_shell.rs`: replaced `assert_eq!(snaps.len(), 2)` with a non-emptiness assertion plus a comment explaining the mailbox property. The existing content assertions (a surviving snapshot contains the canary; none contains `[redacted]`) are unchanged. No retry, sleep, or timing tolerance added.

## Verification

- The fixed test ran 50/50 iterations green locally (Linux, this VM), in addition to 70/70 pre-fix passes of the same test (30 idle, 40 under CPU load) during diagnosis.
- Full `se1_shell` suite: 68 passed, 0 failed (cargo exit 0, untruncated output).
- Full CI re-dispatch at the new HEAD is the consolidation gate; consolidation (fast-forward of `feat/agent-cli-usability`) follows only on a fully green run.
