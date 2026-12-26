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
