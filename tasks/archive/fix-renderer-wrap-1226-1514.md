Agent: Pi
Start time: 2026-12-26 15:14 +0800
End time: 2026-12-26 15:20 +0800

- Outcome: Dynamic live-renderer lines now always fit one terminal row by ANSI- and Unicode-safe truncation with an ellipsis while preserving running/settled trailing suffixes; stderr width is re-read on every redraw with an 80-column fallback. The ask announce format is now `{Provider} | {model}` at every production site.

## Requirements checklist

- [x] Keep every dynamic line (execution and thinking) within one terminal row by truncating visible content with `…` while preserving trailing elapsed/duration suffix.
- [x] Measure visible width in characters, never count or split ANSI escapes, never split multi-byte characters.
- [x] Read terminal width from stderr on each redraw (Windows console screen-buffer info; Unix TIOCGWINSZ), fallback 80 when unknown.
- [x] Leave settled committed lines unchanged and non-terminal path untouched.
- [x] Change announce format everywhere to `{Provider} | {model}` (no prefix, parentheses, or ellipsis) and update pinned tests.
- [x] Add renderer frame/writer tests for truncation with suffix, ANSI ignored, exact-width untouched, 80 fallback.
- [x] Verify Windows natively only: cli crate tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes; report counts and exit codes.
- [x] Complete task record, archive it, commit on feat/parallel-execution, leave tree clean, push.

## What changed

- `cli/src/embedded/live.rs`:
  - Added ANSI-aware width handling: `ansi_sequence_len`, `visible_width`, `take_visible`, `clip_dynamic`, `resolve_width` (`FALLBACK_WIDTH = 80`).
  - `LiveRenderer::frame` now accepts `Option<usize>` terminal width and clips every dynamic line; execution lines split into prefix/suffix so running and settled elapsed/duration suffixes and settled marks remain intact. Thinking lines clip with the same helper.
  - Added per-redraw stderr width queries: Windows `GetConsoleScreenBufferInfo` on `STD_ERROR_HANDLE` using the visible `srWindow` width; Linux/macOS `TIOCGWINSZ` on `STDERR_FILENO`; other platforms `None`.
  - Live announce changed to `{GRAY}{provider} | {model}{RESET}`.
  - Added renderer tests for long running/settled lines with intact suffix, thinking truncation, ANSI/multibyte width handling, exact-width untouched, and unknown-width 80 fallback.
- `cli/src/prepare.rs`, `cli/src/embedded.rs`, `cli/src/daemon.rs`: announce construction changed to `{provider} | {model}` (both daemon diagnostic sites included).
- `cli/tests/cli_ask.rs`: updated pinned announce assertions to `C2 Fixture | fixture-model` and `DeepSeek | ds-model`.
- `cli/src/tests.rs`: updated the arbitrary announce argument fixture to the new format.

## How

Dynamic lines are built as a styled prefix plus a suffix containing the elapsed/duration and reset (or a plain reset for the thinking line). `clip_dynamic` measures visible width by walking Unicode scalar values and treating ANSI CSI/OSC escape sequences as zero-width tokens; when the total exceeds the measured width it takes the prefix up to `width - suffix_width - 1` visible characters, appends `…`, and appends the suffix unchanged. `LiveShared::redraw` calls `query_terminal_width()` on every frame and passes `None` through `resolve_width` on failure, yielding 80 columns. Committed lines still use the full unclipped formatters, and the non-terminal path never enters the live renderer. Announce formatting was updated at each production construction site and at the two daemon diagnostic emissions.

## Verification

Windows native only; no WSL/Linux test, build or verification was run. Each required named suite was run at the final revision:

- `cargo test --manifest-path cli/Cargo.toml --bin gev`: runner exit 0; 207 passed, 0 failed, 3 ignored.
- `cargo test --manifest-path ai/Cargo.toml --lib`: runner exit 0; 687 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: runner exit 0; 84 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: runner exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: runner exit 0; 54 passed, 0 failed, 0 ignored.

Additional affected-test check:

- `cargo test --manifest-path cli/Cargo.toml --test cli_ask`: runner exit 101; 26 passed, 1 failed. The failure is `production_embedded_shell_runs_repeat_commands_and_feeds_results_back` at `cli/tests/cli_ask.rs:317` comparing `follow["consumes"][index]["invocation_id"]` with `results[index]["invocation_id"]` (got 1 vs 2), in existing parallel native-execution log-linkage ordering and unrelated to the renderer/announce edits. The three updated announce assertions in this suite passed.

## Left over

- Extra `cli_ask` suite has the unrelated parallel-execution linkage failure above; no change was made outside scope.
- Linux verification remains separate; no physical interactive TTY resize check was performed (width query compiles on Windows and the width/clipping behavior is covered by unit tests).

## Original prompt


CLI renderer wrap fix — correction prompt

Fix a redraw defect in the embedded CLI live renderer (cli/src/embedded/live.rs), observed live: when a running command's line is wider than the terminal, the line wraps onto several rows, but LiveShared::redraw moves the cursor up by the number of dynamic lines and erases downward — so the erase starts mid-block, and every 100 ms tick leaves another copy of the wrapped line's first row on screen. Short commands render correctly; a ~250-character command at ~120 columns filled the screen with copies of its first row.
The invariant to establish: a dynamic (still-live) line never wraps. Concretely:
When a dynamic line's visible width exceeds the terminal width, shorten it so it fits on one row: mark the cut with an ellipsis (…), and keep the line's trailing elapsed/duration suffix visible — cut from the command text, not from the suffix. ANSI escape sequences do not count toward the width and must never be split; count characters, not bytes, and never split a multi-byte character.
This applies to every dynamic line the renderer draws (execution lines, the thinking line), not only execution lines.
Settled (committed) lines are unchanged: they print in full, once, and wrapping there is harmless.
Terminal width comes from the stderr terminal itself (Windows: the console screen-buffer info for the stderr handle; Unix: TIOCGWINSZ on stderr), read on each redraw so a mid-run resize is picked up. When the width cannot be determined, fall back to 80.
The non-terminal path is untouched: no escape codes, today's diagnostics behaviour.
One more display change in the same commit — the ask announce format. Everywhere the announce is printed, it changes from gev: asking {Provider} ({model})… to just {Provider} | {model} — no gev: prefix, no parentheses, no ellipsis. The sites: the live renderer's gray announce (cli/src/embedded/live.rs), the shared construction in cli/src/prepare.rs, the embedded path (cli/src/embedded.rs), and the daemon route's diagnostic announces (cli/src/daemon.rs, two sites). The live renderer's version keeps its gray colouring. Tests that pin the old announce text are updated to the new format.
Tests: the renderer's frame/writer tests gain cases pinning the invariant — a dynamic line longer than the width comes out fitting one row with the ellipsis and the suffix intact; ANSI sequences are not counted or split; a line exactly at the width is left untouched; an unknown width uses the 80-column fallback. Existing renderer tests stay green.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Commit on feat/parallel-execution on top of 44f008f; leave the tree clean; push when you finished.
