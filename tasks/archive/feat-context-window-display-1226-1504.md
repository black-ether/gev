Agent: Pi
Start time: 2026-12-26 15:04 +0800
End time: 2026-12-26 15:09 +0800

- Outcome: The CLI live renderer now appends a context-usage segment to each round's stats line when the effective configuration carries a declared context window; unknown windows leave the v1 line byte-identical.

## Requirements checklist

- [x] Append ` · [{context}%/{window}]` to live renderer per-round stats when effective config carries a context window.
- [x] Compute one-decimal prompt-token percentage and compact window (`128k`, `1.0M`); use existing threshold colour rule.
- [x] Apply the window in effect for each round's effective model.
- [x] Omit the segment when no window is known (exact v1 line).
- [x] Add renderer frame-function tests for known window, absent window, and changed model window.
- [x] Verify Windows natively once each: cli crate tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes; report counts and exit codes.
- [x] Record completion in task record, archive it, commit on feat/parallel-execution, leave tree clean, do not push.

## What changed

- `cli/src/embedded/live.rs`: `LiveRenderer` tracks the `context_window` in effect for the current round; `start_ask` and `begin_round` receive it explicitly, `Live::apply_batch` reads it from the current session effective config, and `stats_line` appends the gray base segment with colored one-decimal percentage and compact window when a prompt count and window are present.
- Added `compact_window` (`128k`, `1.0M` formatting distinct from v1 token compaction), a shared `percentage_color` helper used by both existing bump percentages and the new context percentage, and `context_part`.
- `cli/src/embedded.rs`: passes `ask.config.context_window` into `Live::ask_started`.
- Tests in `cli/src/embedded/live.rs`: known window at `7.2%/1.0M` with threshold colour check at `10.0%/128k`, unknown window retaining the exact v1 line, and a two-round model/window switch (`128k` green `7.2%` then `64k` yellow `14.4%`) asserted through frames.

## How

The renderer stores the window selected for each round rather than deriving it at display time from a global. `start_ask` seeds it from the effective config; each subsequent `begin_round` receives the current session effective config's window (so a model/window change applies from that round on), and `record_usage` formats the just-completed round's prompt-token percentage against that round's stored window. Percentages share one threshold colour helper (yellow at 10% or above, green below). The v1 branch strings are unchanged when no window is present; the new segment begins with ` · [` and uses the existing gray base with only the percentage colored, matching bump rendering.

## Verification

Windows native only; no WSL/Linux test, build or verification was run. Each named suite was run at the final revision:

- `cargo test --manifest-path cli/Cargo.toml --bin gev`: runner exit 0; 202 passed, 0 failed, 3 ignored. An initial run exited 101 with 2 assertions failing because the new segment emitted a redundant gray escape before the leading space; the formatter was corrected and the suite reran green with the counts above.
- `cargo test --manifest-path ai/Cargo.toml --lib`: runner exit 0; 687 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: runner exit 0; 84 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: runner exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: runner exit 0; 54 passed, 0 failed, 0 ignored.

## Left over

- Not pushed, per instruction to push only when asked.
- Linux verification remains separate; no physical interactive TTY visual check was performed, with frame and formatter behavior covered by the renderer unit tests.

## Original prompt


Context window, v2 Part 2 (display) — implementation prompt for Pi
Base: the v1 CLI renderer commit and the v2 Part 1 (config) 

Show context usage in the CLI live renderer's per-round stats line, using the context window that v2 Part 1 resolves onto the effective config.
Specification:
When the effective config for the round carries a context window, the stats line gains a final segment:  · [{context}%/{window}]. The context figure is the just-completed round's prompt tokens as a percentage of the window, shown with one decimal (e.g. 7.2%/1.0M). The window is formatted as a compact number only (128k, 1.0M).
The percentage uses the same colour rule as the rest of the stats line (yellow at 10% or above, green below), per the prototype's single percentage helper.
The window used for a round is the one in effect for that round's model; if the effective model changes between rounds, the new window applies from that round on.
When no window is known for the effective model, the segment is omitted and the line is exactly the v1 line. Nothing else in the presentation changes.
Tests: frame-function tests in the renderer's existing test style — the segment appears with the correct percentage and compact window when a window is known; it is absent when none is known; a round whose model has a different window uses that window. The existing renderer and suite behaviour is otherwise unchanged.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Commit on feat/parallel-execution; leave the tree clean; do not push unless asked.
Verification scope — firm rule, no exceptions. Run tests on Windows natively only. Do not run any test, build, or verification under WSL or any Linux environment — Linux verification is handled separately (Ether's VM and CI) and is not part of your work, however relevant it looks. Run only these, once each: the cli crate's tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes. Report per-suite counts with the runner's own exit codes. If a named test cannot run on Windows, or a failure looks Linux-specific, report it as not run and move on — do not switch environments to cover it.
