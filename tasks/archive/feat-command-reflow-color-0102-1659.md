Agent: gev agent
Start time: 2027-01-02 16:59 +0800
End time: 2027-01-02 17:30 +0800

- Outcome: done — command display now reflows and colours composed/heredoc commands in `cli/src/embedded/command_render.rs`, shared by the live `LiveRenderer` and the non-terminal `PlainDisplay`. Settled/committed lines show the full command (no truncation or dropped lines), with heredoc bodies in dark gray and `✓`/`✗ · Ns` on the last line; running dynamic lines stay full up to three reflowed lines and compact to first line + `…` + timer above three, then expand when settled. Branch `feat/command-reflow-color` is created off `feat/longer-line-editor` @ `4026528` and pushed; not merged.

## Requirements checklist

- [x] Create `feat/command-reflow-color` off `feat/longer-line-editor` @ `4026528`; do not merge
- [x] Pure, unit-testable command renderer module (`render_command`, `render_running`, `render_settled`), display-only; execution, session recording and secret scrubbing paths unchanged
- [x] Split on top-level `&&`, `||`, `;`, `|` with quote/heredoc awareness; first line `$ `, continuations two spaces, operators kept at line end
- [x] Heredocs `<<EOF`, `<<'EOF'`, `<<"EOF"`, `<<-EOF` (including `python - <<'PY'`): body four spaces dark gray with no token colouring, delimiter alone indented two, real newlines and no `\u{a}`; PowerShell here-strings deferred as a follow-up
- [x] Long lines wrap at terminal width with two-space hanging indent; settled/committed rendering keeps all content (display event now carries the full command; renderer never clips settled lines)
- [x] Token colours: command pink 95, flags light blue 96, paths gray 37, variables dark green 32, quoted strings white 97, operators green 92, heredoc body dark gray 90, rest default; reset at every line end; plain style zero ANSI
- [x] Settled suffix `✓`/`✗ · Ns` on the last line with green/red mark; running ≤3 lines full with timer on last line, >3 first sub-command line + `…` + timer; full reflow on settle; dynamic repaint reuses existing line-count-aware redraw
- [x] Golden unit tests for splitting/quotes/heredoc, token classification, heredoc rendering, wrapping, plain style, running ≤3 vs >3, suffix semantics, long/heredoc completeness; updated only old-format/semantics-pinned `live.rs` tests with justification below
- [x] Focused tests, compile, fmt/clippy per repo convention, isolated ConPTY smoke through `gev -a` and `--longer` with composed heredoc command; captured frame and report below; unverified items listed
- [x] Push branch; report sha, files, tests, output, unverified items

## What changed

- `cli/src/embedded/command_render.rs` (new): pure scanner/layout/renderer.
  - `render_command(command, width, style) -> Vec<String>`, `render_running(...)`, `render_full_running` (`render_running_full`), and `render_settled(...)`; only `unicode_width` plus the existing `Style`/`clip_dynamic` helpers.
  - Token scanner tracks single/double quotes and heredoc state; splits top-level `&&`, `||`, `;`, `|`; keeps operators at line end; parses `<<`, `<<-` delimiters (bare/single/double quoted) and consumes body lines through the matching delimiter.
  - Approximate token classification per the requested palette, line-end reset, line wrapping with two-space hanging indent (including heredoc bodies), and plain-style exact text with no escapes.
  - Display-safe handling: decodes only whitespace escapes (`\u{a}`, `\u{d}`, `\u{9}`) that earlier display fields emitted, leaves non-whitespace escapes (notably `\u{1b}`) literal, and escapes raw control/bidi characters rather than emitting them; `[redacted]`/scrubbed text is never decoded or restored.
- `cli/src/embedded/live.rs`: replaced `execution_parts`/`execution_line`/`dynamic_execution_line` with the pure renderer; `LiveRenderer` now emits reflowed dynamic lines and full settled/committed lines; `PlainDisplay` tracks executions and emits settled plain reflow lines; `Style` and `clip_dynamic` exposed crate-wide for the renderer.
- `cli/src/embedded.rs`: registers the new `embedded/command_render.rs` module.
- `ai/src/session/native.rs` + `ai/src/session.rs`: `Outcome::ExecutionStarted.command` now carries the full command for display (newlines intact) so the renderer can show full content; `record_command` still records the existing bounded/escaped `description.command.text`, and execution/scrubbing code is untouched.

## How

The renderer parses the command into logical blocks (command sub-lines and heredoc body/delimiter lines), wraps each block by display cells, then renders styled spans. Running display counts base reflow lines: ≤3 lines get the timer appended as a suffix segment (wrapped by the same layout); >3 lines take the first rendered sub-command line, clip it ANSI-aware to terminal width and append `… · Ns`. Settled rendering appends `✓`/`✗` (green/red) and `· Ns` to the last block so the suffix wraps with the last line rather than overflowing. `LiveShared::redraw` already walks back by the previous dynamic line count and clears below, so a 1-line compact running frame expanding to 7 settled lines (and shrinking back) repaints without residue.

Existing `live.rs` tests updated only where the old `$ command · Ns` monochrome/single-line format changed: `started_execution_produces_a_ticking_line`, `parallel_batch_lines_flip_independently_as_completions_arrive_out_of_order`, `settled_line_carries_outcome_measured_duration_not_local_clock`, `long_dynamic_execution_line_fits_with_ellipsis_and_suffix_intact`, `dynamic_width_ignores_ansi_and_never_splits_multibyte_characters`, `dynamic_line_exactly_at_terminal_width_is_untouched`, `unknown_width_falls_back_to_80_columns`, `live_renderer_places_file_rows_under_settled_commands_and_summary_after_answer`, `checkpoint_lines_render_gray_after_round_settled_lines_and_plain_identically`. Each now asserts stripped text plus the new colour/mark/width/full-reflow semantics (for example the 200-char command is 3 reflowed lines so it now stays fully visible while running, and the long command's settled frame is full multi-line rather than clipped).

## Verification

- `cargo test --manifest-path cli/Cargo.toml --bin gev embedded::` — 59 passed, 0 failed (includes 13 new `command_render` tests and 2 new live/plain heredoc tests).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell_recording --test se1_shell_native` — 19 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask production_agent_combines_with_provider_override_and_clean_success_output` — 1 passed, 0 failed.
- `cargo check --manifest-path cli/Cargo.toml --all-targets` — clean (pre-existing dead-code warnings).
- `cargo check --manifest-path ai/Cargo.toml --all-targets` — clean (pre-existing unused-import warnings in windows transport).
- `rustfmt --edition 2021 --check cli/src/embedded/command_render.rs` — clean. Existing `live.rs`/`ai` files were not rustfmt-clean before this task; only the new module was formatted/checked.
- `cargo clippy --manifest-path cli/Cargo.toml --all-targets` — exits 101 on the pre-existing `clippy::never_loop` deny in untouched `cli/src/daemon.rs:2816`; no diagnostics in `command_render.rs` or the changed execution paths after fixing one iterator warning.
- ConPTY smoke (`../scratch/gev/command-reflow-color/smoke.py`, pywinpty 3.1.2; isolated `GEV_CONFIG_DIR`, `GEV_AI_LOG_DIR` private under `~/.gev`, `GEV_TMP_DIR`, `HOME`/`USERPROFILE`, local 127.0.0.1 stub provider; config `sfx = "off"`, never `--no-sfx`; run for both `gev -a --profile shell` and `gev --longer --profile shell`):
  - Stub command executed (2 requests each, answer `SMOKE-ANSWER`, session recorded under isolated logs):
    ```
    echo --flag src/lib.rs $HOME %TEMP% "quoted value" && python - <<'PY'
    print("alpha --flag src/lib.rs $HOME %TEMP%")
    print("beta && gamma | delta ; echo")
    PY
    sleep 1 && echo tail
    ```
  - Running captured frame (both invocations): `$ echo --flag src/lib.rs $HOME %TEMP% "quoted value" && … · 0.0s`
  - Settled captured frame (both invocations, ANSI stripped; raw transcript contained SGR 95/96/37/32/97/92/90 and resets, 229-233 occurrences of each token colour and 1859 resets for `-a`):
    ```
    $ echo --flag src/lib.rs $HOME %TEMP% "quoted value" &&
      python - <<'PY'
        print("alpha --flag src/lib.rs $HOME %TEMP%")
        print("beta && gamma | delta ; echo")
      PY
      sleep 1 &&
      echo tail ✓ · 1.2s
    ```
    (In the real frame the two body lines are indented four spaces and coloured dark gray; the `PY` delimiter is indented two; `… ` and `✓`/timer carry their marks. `literal \u{a} on screen: False` for both.)
  - Both invocations completed their turn and rendered `SMOKE-ANSWER`; the command ran under verified Git Bash (`bash.exe`) with the heredoc content executed once. Isolated logs and scratch env removed after capture.

## Left over

- Physical Windows Terminal look-and-feel is Jojo's gate (ConPTY engine only was exercised).
- PowerShell here-strings (`@"…"@`) are not specially detected; the scanner still keeps them intact (quoted token) but does not style their body as a heredoc — noted as follow-up.
- Full suite and CI were not run/polled per instruction; only focused bindings/smoke were verified.
- Commands containing operators *inside* heredoc header lines are split before the body is emitted (e.g. heredoc header followed by `&& cmd` shows the continuation line before body/delimiter); body parsing and content preservation are unaffected. Not a stated requirement case; noted as approximation.
- Scratch `../scratch/gev/command-reflow-color/` and the private smoke log directory were removed after verification; no task-owned repository artifacts remain beyond the committed task record.

## Original prompt
