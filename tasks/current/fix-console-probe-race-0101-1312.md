Agent: pi (DeepSeek-V4.1-Flash-1214)
Start time: 2027-01-01T13:12:33+08:00
End time:

- Outcome:

## Requirements checklist

- [ ] Root-cause where console probe output corruption enters (shared console writes vs pipe capture vs parsing).
- [ ] Fix test isolation properly with smallest correct scope; no robust-parse hiding, no retry loop.
- [ ] Verify `cd ai; cargo nextest run --all --no-fail-fast` at least twice on Windows-native, quiet/oneshot.
- [ ] Commit and push only when done; no CI watch.
- [ ] Report root cause and verification.

## What changed

- `ai/tests/fixtures/h2a/probe_common.rs`: `console_process_count` now resizes its `GetConsoleProcessList` buffer from the required count returned when the initial 16-entry buffer is too small, instead of emitting the non-numeric `overflow:<count>` sentinel.

## How

- Traced the output path: child stdout, parent report, and GUI report each travel over dedicated anonymous pipes set up by `launch`; shared-console processes cannot write into those pipes or interleave lines. The non-numeric value came from the probe fixture itself: `GetConsoleProcessList` returns the required entry count when its fixed 16-entry buffer is too small, and the fixture formatted that as `overflow:<n>`, so `.parse()` failed with `InvalidDigit`.
- Reproduced the baseline full-suite failure (`ai` 1022 run: 1021 passed, 1 failed) at `console_probe_tests.rs:312`; reproduced the exact fixture behaviour with 20 concurrent console processes as `OBS console_process_count=overflow:45`. After the resize fix the same overload reports `OBS console_process_count=45`, preserving the assertion that a shared console has `> 1` process and a hidden private console has exactly `1`.

## Verification

- Baseline full `cd ai; cargo nextest run --all --no-fail-fast` (clean 0ddaf59): 1022 run, 1021 passed, 1 failed, 1 skipped; failure `console_parent_shares_console_hidden_gets_private_console` `ParseIntError { kind: InvalidDigit }` at line 312.
- Targeted `cd ai; cargo nextest run --lib console_probe_tests --no-fail-fast`: passed.
- Fixture overload probe with 20 concurrent console processes: `console_process_count=45` (numeric).

## Left over

## Original prompt
