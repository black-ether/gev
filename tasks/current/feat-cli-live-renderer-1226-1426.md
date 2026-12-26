Agent: Pi
Start time: 2026-12-26 14:26 +0800
End time:

- Outcome:

## Requirements checklist

- [ ] Add execution-started session outcome carrying execution id and display-safe command (base outcome absent locally).
- [ ] Render bold per-round header, gray announce, animated thinking indicator, running/settled command lines, and gray per-round stats on stderr only when stderr is a TTY.
- [ ] Enable Windows VT processing before ANSI and fall back to today's non-terminal behavior when unavailable.
- [ ] Keep stdout answer-only and non-terminal stderr byte-for-byte unchanged; suppress only per-completion execution diagnostics while live.
- [ ] Keep frame computation pure and unit-tested: started ticking line, parallel independent settlement out of order, measured duration, compact stats/bump/round1/no-usage.
- [ ] Verify Windows natively once each: cli crate tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes; report counts and exit codes.
- [ ] Commit on feat/parallel-execution, leave tree clean, push when finished.

## What changed

## How

## Verification

## Left over

## Original prompt
