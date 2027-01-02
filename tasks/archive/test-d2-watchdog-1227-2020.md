Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-27T20:20:17+08:00
End time: 2026-12-27T20:21:19+08:00

- Outcome: Raised only the D2 test's two watchdog deadlines to 60 s and made each timeout name the fault-matrix stage and wait target.

## Requirements checklist

- [x] Raise only the watchdog deadline in `d2_health_survives_recording_faults` from 10 s to 60 s.
- [x] Make its failure message say which stage it was waiting on.
- [x] Keep product code and the other checks unchanged.
- [x] Commit separately from the investigation record, then push with the investigation record.

## What changed

- `cli/tests/support/se3_cases.rs`: added `watchdog_until(ready, deadline, waiting)` beside the unchanged 10 s `watchdog`. Both watchdogs inside `d2_health_survives_recording_faults` now use 60 s and report the current `stage`, `unwind`, `unresolved`, `transfer` values plus whether they were waiting for initial dispatch or turn end/retirement. No product code or other test checks changed.

## How

- Kept the existing `watchdog` helper and all its other call sites untouched so other checks retain their 10 s deadline and assertion.
- Routed only the two D2 polling waits through the new helper with descriptive labels.

## Verification

- `cargo test --manifest-path cli/Cargo.toml d2_health_survives_recording_faults` on Windows natively: both the `--bin gev` unit test and `tests/se3_embedded.rs` integration test passed (`1 passed` each; 16.27 s and 15.08 s).
- Verified via diff that only `cli/tests/support/se3_cases.rs` changed; product code and other checks are untouched.

## Left over

- None.

## Original prompt


Raise only the watchdog deadline in d2_health_survives_recording_faults from 10 s to 60 s. Make its failure message say which stage it was waiting on. Keep product code and the other checks unchanged. Commit separately, then push it with the investigation record.
