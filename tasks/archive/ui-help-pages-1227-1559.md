Agent: Pi
Start time: 2026-12-27 15:59 +0800
End time: 2026-12-27 16:02 +0800

- Outcome: Replaced the main `gev --help` page with the one-screen prototype (16 items across USAGE, EDIT, CONFIGURE, OPTIONS plus the config path and `--help-all` pointer), added `gev --help-all` with the advanced grouped sections, moved daemon/session/logging/shell/exit-code detail off the main page, and added terminal-only ANSI styling with `NO_COLOR` and `--no-color` support. Piped help remains plain text with the same layout.

## Requirements checklist

- [x] Replace the main `gev --help` / `-h` page with the prototype layout: tagline, USAGE, EDIT, CONFIGURE, OPTIONS, config footer, and `--help-all` pointer (16 items, one screen, ~80 columns).
- [x] Add `gev --help-all` with the advanced page grouped into SESSIONS, DAEMON, SHELL EXECUTION, LOGGING, CONFIG, MAINTENANCE, and EXIT CODES.
- [x] Move daemon, sessions, logging fine print, shell restrictions, rollback, and exit codes off the main page to `--help-all`; keep logging detail to the two prototype lines.
- [x] Style section headers green bold, command/flag left columns bold, descriptions and tagline/footer paths plain; nothing else colored.
- [x] Emit color only when stdout is a terminal; honor `NO_COLOR` and `--no-color`; piped help is plain text with byte-identical layout.
- [x] Do not add a `gev help` subcommand; keep topic detail on `gev <command> --help`.
- [x] Update and add tests for main page, advanced page, moved items, color gating, and plain/styled layout parity.
- [x] Run relevant CLI verification, commit task changes with the record, and archive the record on closure.

## What changed

- `cli/src/help.rs` (new): structured `Page::Main` and `Page::All` layouts rendered plain or styled from one definition; green-bold headers (`1;32`), bold command/flag left columns, plain descriptions/tagline/footer paths; `color_enabled` honors terminal status, `--no-color`, and non-empty `NO_COLOR`; unit tests for layout parity, styling scope, and color gating.
- `cli/src/main.rs`: removed the old `HELP` string; added `parse_help_invocation` routing `--help`/`-h`/`--help-all` with optional `--no-color` in either order; terminal color decision uses stdout for help pages and stderr for the no-question usage help; kept `gev help` un-routed as a question.
- `cli/src/tests.rs`: replaced old main-help assertions with main-page and advanced-page coverage, moved-item exclusions, width/line-count bounds, help route parsing, and updated session/longer assertions.
- `cli/tests/cli_ask.rs`: binary-level checks for plain piped `--help`, `--help-all`, and `--no-color` parity.

## How

`help.rs` stores each page as a list of rows/headers/plain lines with a fixed description column (30 main, 34 advanced). Rendering emits ANSI only around headers and bold left-column cells when enabled; the same text and padding are emitted otherwise, so stripping ANSI from styled output equals the piped plain output byte-for-byte. Help routing accepts only help tokens plus `--no-color`, before the normal command/ask dispatch, so no `help` subcommand is introduced.

## Verification

- `cargo check --manifest-path cli/Cargo.toml --all-targets`: exit 0, pre-existing warnings only.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 230 passed, 0 failed, 3 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask`: exit 0; 36 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command`: exit 0; 11 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: exit 0; 26 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_model`: exit 0; 4 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_recovery`: exit 0; 1 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_setup`: exit 0; 3 passed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 52 passed.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded`: exit 101; 48 passed, 1 failed (`interrupt_guard_restores_the_previous_handler`, watchdog timeout at `tests/support/se3_cases.rs:126`). Same known pre-existing non-interactive Windows console limitation recorded in prior tasks; unrelated to help changes.
- Inspected actual binary output: main page 28 lines, advanced page 51 lines, no line exceeds 80 columns.
- `git diff --check`: exit 0.
- Not run: Linux/macOS builds and tests.

## Left over

- No known functional leftovers. Pre-existing untracked `C：tempusage.txt` was not created or modified and remains untouched. The known `se3_embedded` Windows console-handler test failure is pre-existing. Local commit only; push not requested.

## Original prompt
