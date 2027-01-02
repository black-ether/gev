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


update the gev help page based on this:
# gev help — layout prototype

## Style

- Section headers (`USAGE`, `EDIT`, …): **green, bold**.
- Commands and flags (left column): **bold**, default color.
- Descriptions (right column): plain, default color.
- Tagline and footer paths: plain. Nothing else is colored.
- Color only when stderr/stdout is a terminal; honor `NO_COLOR`
  and `--no-color` conventions gev already uses elsewhere.
  Piped help is plain text, byte-identical layout.

In the mockups below, `**bold**` marks the bold spans; headers are
additionally green. The mockups are layout, not literal output.

## Principles

1. Main page fits one screen (~25 lines, 80 columns). A new user can
   read all of it.
2. One line per item. No parenthetical essays; detail lives on the
   advanced page.
3. Group by what the user wants to do: Ask, Edit, Configure.
4. Advanced machinery (daemon, sessions, logging, exit codes) is one
   pointer away, never mixed into the main list.
5. `gev help …` does not exist — `help` would be parsed as a
   question. The advanced page is `gev --help-all`; topic detail is
   `gev <command> --help`.

## Page 1 — `gev --help` (also `gev -h`)

```
gev — AI, right in your terminal

**USAGE**                                    ← green bold
    **gev "question"**            ask
    **gev -a "task"**             ask, with shell execution
    **gev -c "instruction"**      print a shell command for it
    **gev --file <path> "…"**     ask about a file
    **… | gev "question"**        ask about piped text
    **gev "question" --longer**   keep asking in one session

**EDIT**
    **gev open <path>**           open in the editor
    **gev new <path>**            create and edit a new file

**CONFIGURE**
    **gev model**                 provider and model settings
    **gev profile**               named configuration profiles
    **gev ext**                   extensions

**OPTIONS**
    **--provider <name>**         use one provider, this once
    **--model <id>**              use one model, this once
    **--profile <name>**          use one profile, this once
    **--version**                 show version
    **--update**                  install a verified release

Config:  ~/.config/gev/ai.toml
More:    **gev --help-all**       daemon, sessions, logging, exit codes
```

Notes on page 1 choices:

- Tagline replaces "ask a question, answered by your configured AI
  provider" — shorter, and it is the product line.
- `-a` description drops "autonomous … (-a/--agent, this once)".
  The long form `--agent` and the safety story live on the advanced
  page, stated once, properly.
- `--log`, `--shell`, `--detach`, `--session`, `--serve-ai`,
  `--rollback` move to advanced. Real features, none of them
  first-week features.
- Config path on page 1: "where is the config file" is the question
  new users actually ask. Verified against `ai/src/paths.rs`:
  `~/.config/gev/ai.toml`, profiles in `~/.config/gev/profiles/`,
  `GEV_CONFIG_DIR` overrides the directory.

## Page 2 — `gev --help-all`

```
gev — advanced

**SESSIONS**
    **gev "question" --longer**       keep asking in one session
    **gev session list**              list recorded sessions
    **gev session resume <id>**       resume a recorded session
    **gev session delete <id>**       delete a recorded session
    **gev --session new "…"**         start a daemon-retained conversation
    **gev --session <id> "…"**        continue it (id printed on stderr)
    **gev --close-session <id>**      end it

**DAEMON**
    **gev daemon start|stop|restart|status|logs**
    **gev --serve-ai**                serve daemon asks in the foreground
    **gev --detach "…"**              ask as a daemon-owned execution
    **gev --attach <turn>**           follow a detached execution
    **gev --cancel-turn <turn>**      end a detached execution

    The daemon uses its own proxy environment and config.
    Restart it to pick up new settings.

**SHELL EXECUTION**
    **gev -a "task"**                 autonomous shell execution, this once
    **gev --agent "task"**            same, long form
    **gev -c "instruction"**          print a command, run nothing
    **gev -c --shell <name> "…"**     print it in that shell dialect

    Shell execution is off by default. Profiles may opt in
    (gev profile). -a inherits the effective provider, model,
    credentials and configuration. -a cannot combine with -c,
    --backend daemon, --session or --detach.

**LOGGING**
    **gev --log "question"**          record this ask

    Asks with shell execution record by default; -c does not.
    Recordings: ~/.gev/sessions (GEV_AI_LOG_DIR overrides).

**CONFIG**
    ~/.config/gev/ai.toml             providers and models
    ~/.config/gev/profiles/           named profiles
    GEV_CONFIG_DIR                    overrides the config directory

**MAINTENANCE**
    **gev --update**                  install a verified release
    **gev --rollback**                restore the previous version
    **gev --version**                 show version

**EXIT CODES**
    0 success · 1 failure · 2 usage error
    3 unconfirmed shell shutdown · 130 interrupted
```

Logging detail deliberately cut to two lines. The full rules
(leading `--log` scope, `ai.toml log_dir`, empty-value fallthrough)
belong in docs, not help; the two lines above cover what a user
deciding whether to pass `--log` needs.

## Topic detail — `gev <command> --help`

Each subcommand owns its detail: `gev model --help`,
`gev profile --help`, `gev ext --help`, `gev daemon --help`,
`gev session --help`. No `gev help <topic>` routing — it collides
with ask parsing.

## What moved where

| Was on main page | Now |
|---|---|
| `--detach`, `--attach`, `--cancel-turn` | `--help-all` · DAEMON |
| `--serve-ai`, daemon verbs, proxy note | `--help-all` · DAEMON |
| `--session`, `--close-session` | `--help-all` · SESSIONS |
| `session list\|resume\|delete` | `--help-all` · SESSIONS |
| `--rollback` | `--help-all` · MAINTENANCE |
| `--log`, logging rules | `--help-all` · LOGGING (shortened) |
| shell safety paragraph, `-a` restrictions | `--help-all` · SHELL EXECUTION |
| exit codes | `--help-all` · EXIT CODES |
| `--shell <name>` dialect | `--help-all` · SHELL EXECUTION |
| — (new) | config path, page 1 footer + CONFIG section |

Nothing deleted except logging fine print, noted above. Main page:
16 items. Advanced page: the rest, grouped.

follow flowork, leave the original prompt section empty, i'll pasted it in myself
