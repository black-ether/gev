Agent: gev agent
Start time: 2027-01-02T18:07:50+08:00
End time: 2027-01-02T18:19:56+08:00

- Outcome: done — added `gev pro` (no-prompt prompt entry, optional first prompt, ask selection flags, single shell loop with profile shell opt-out respected without an attached executor), removed `--longer` with a `gev pro` pointer, replaced both help pages' rows, and updated task-owned tests. Branch `feat/pro-subcommand` off `feat/longer-line-editor` @ `4026528` pushed, not merged. Focused tests, compile, clippy/fmt checks and isolated ConPTY/stub smoke pass.

## Requirements checklist

- [x] Branch `feat/pro-subcommand` created off `feat/longer-line-editor` @ `4026528`; pushed when done, not merged
- [x] Add `gev pro` subcommand (first argument only): enters continuous session at `> ` prompt with no initial turn; `gev pro "task"` runs turn 1 then continues; `--profile/--provider/--model` work as asks
- [x] One loop path (shell loop); shell-standing profile opt-out respected with no executor attached and plain turns; `gev session resume` unchanged; one-shot asks unchanged
- [x] Remove `--longer`: usage error exit 2 pointing at `gev pro` (leading, trailing, `-c` either side, `pro`); help rows replaced with `gev pro` / `gev pro "task"`; no user-facing docs described `--longer` as current; historical records untouched
- [x] Parsing care: `pro` only as first argument; unknown flags after `pro` are usage errors; prompt starting with `-` requires `--` and the existing parser convention is reused
- [x] Tests: argument parsing for `gev pro`, `gev pro "task"`, `gev pro --profile x`, `--longer` error message, quoted question starting with `pro`; loop-entry test that pro with no prompt creates no turn before first input; each test justified below
- [x] Verification: focused tests + compile + fmt/clippy checks + smoke with isolated config/session dirs and stub provider in ConPTY: `gev pro` prompt/no turn, paste+submit one turn, `gev pro "task"` turn 1 then prompt/follow-up, `gev --longer` error points at pro, `gev --help`/`--help-all` pro rows
- [x] Not run: full suite, CI polling; physical WT feel is Jojo's gate

## What changed

- `cli/src/main.rs`: `pro` first-argument route; `ProArgs`/`parse_pro_args` over the ask flag grammar; rejects `--backend daemon`, `--session`, `--detach`, `--file`, and dash-leading prompts without `--`; `AskParseError::LongerRemoved` and `NotWithPro`; removed `longer` from `AskArgs`, the ask route checks, and piped-stdin refusal.
- `cli/src/ask.rs`: `ProSpec`/`pro` prepare and profile-default presentation/schedule policy then call the shared loop; removed `AskSpec.longer`.
- `cli/src/prepare.rs`: extracted `apply_sfx`; removed the `longer` branch from `dispatch_after_prepare`.
- `cli/src/chat.rs`: removed `run_plain_loop`; renamed the loop entry to `run_pro`/`run_pro_with_reader` with optional initial turn; always calls `run_shell_loop` with a `shell` flag.
- `cli/src/command.rs`: `--longer` in the `-c` parser returns the removed-flag error in both positions; removed conflict tracking.
- `cli/src/session_cmd.rs`: resume uses `run_shell_loop` with the prepared shell flag (same editor/loop, no plain-loop selector).
- `cli/src/embedded.rs` + `cli/src/embedded/finish.rs`: `EmbeddedOwner.executor` is optional; shell-disabled `ShellChat` binds no platform executor (and does not claim the Unix registry), attaches no executor to the Session, drives plain turns, and finishes without executor shutdown. One-shot and shell-enabled owners still bind and attach the executor.
- `cli/src/help.rs`: both MAIN and ALL replace the `--longer` row with `gev pro` (desc `agent session, keep asking`) and `gev pro "task"` (desc `start with that task`).
- `cli/src/line_editor.rs`: module comment now names `gev pro` / `session resume`.
- `cli/src/tests.rs`: pro parse/flag tests, removed-`--longer` tests, help assertions (18 main-page items, both pro rows in both pages, no `--longer`), pro no-initial loop-entry test, renamed/updated loop tests, shell opt-out assertion.
- `cli/tests/cli_ask.rs`: replaced the old `--longer` usage test with a binary test proving a quoted question starting with `pro` still asks, and every `--longer` position exits 2 with a `gev pro` pointer before any request.
- `cli/tests/support/se3_cases.rs`: adapted test probe/executor access to the optional owner executor.
- No user-facing docs mentioned `--longer` as current behaviour outside help; historical task records stayed untouched.

## How

- **Pro parsing**: `pro` is matched only as the first argv token in `run_invocation`, alongside `model`/`config`/`session`. `parse_pro_args` reuses `parse_ask_args` so `--profile`/`--provider`/`--model`, output, logging, sfx and shell flags behave as asks; `question_tokens` join into the optional first turn. Rejected flags are usage errors, not prompt text. The existing `--` convention is supported for a single-dash-leading prompt (`gev pro -- -task`); a double-dash-leading prompt is still rejected by the existing parser as flag-in-question (no new syntax invented). A dash-leading prompt without `--` is a usage error for `pro`.
- **One loop path**: `run_pro` always enters `run_shell_loop`. `run_pro_with_reader(None, ...)` starts with no pending turn, so the loop calls `read()` first and creates/records nothing before the first submitted line. `ShellChat::start` receives `shell` from `shell_scope::prepare`; when a profile or `--no-shell` disables SHELL, `EmbeddedOwner` is bound without a platform executor (avoiding Unix singleton claim too), no executor is attached to the Session, and turns run on the same loop with plain/no-shell advertisement. Session resume calls the same loop with its prepared shell flag.
- **Removed `--longer`**: the parser arm and post-question flag scan return `LongerRemoved`, rendered as `gev: --longer was removed — use \`gev pro\` for the continuous agent session (see \`gev --help\`)`; `-c` parsing returns the same. All exits are 2 before configuration or network work.
- **Recording**: pro keeps the existing `--log`/`--no-log`/profile recording resolution and `--sfx` persistence via the extracted `apply_sfx`.

## Verification

- Compile: `cargo check --manifest-path cli/Cargo.toml --all-targets` — clean (existing warnings only).
- Focused unit tests:
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- tests::pro_` — 5 passed, 0 failed. Covers `pro_parses_prompt_selection_and_rejects_unknown_flags` (no prompt, task, joined args, profile/provider/model, unknown/unsupported flags, dash/`--` convention), `pro_without_prompt_records_no_turn_before_first_input` (asserts no chat request when the loop first asks for input, exactly one turn/request after the first line, one recorded session with 1 turn, and no shell tool under a standing profile shell opt-out), `pro_loop_runs_two_turns...` (plain path empty line ignored, two turns in one session), `pro_loop_works_with_agent_shell_enabled` (shell advertised, two turns), `pro_loop_schedule_advertisement_respects_profile_and_shell_gates` (schedule gates and no shell tool when opted out).
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- tests::longer_is_removed_and_points_at_pro` — 1 passed. Pins message content pointing at `gev pro` for leading/trailing/pro/`-c` forms and exits 2.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- tests::help_advertises_sessions_and_pro` — 1 passed; earlier `cargo test ... --bin gev -- help` ran 15 passed including `main_help_is_the_one_screen_layout` (now 18 items) and `advanced_help_groups_the_moved_machinery`.
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- session_cmd::tests` — 5 passed.
- Focused binary tests:
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask -- longer_is_removed_with_pro_hint_and_quoted_pro_question_still_asks` — 1 passed. Proves `gev "pro tips for rust"` still sends one ordinary one-shot ask; all `--longer` forms exit 2 pointing at `gev pro` with no request sent.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask -- resume_` — 6 passed (resume header/log/state/schedule/lock tests unchanged).
- Clippy: `cargo clippy --manifest-path cli/Cargo.toml --all-targets` exits non-zero only on the pre-existing deny `clippy::never_loop` in untouched `cli/src/daemon.rs:2816`; no clippy errors in touched files; warnings in touched files are the existing patterns (`too_many_arguments`, pre-existing dead code, etc.). Removed the new collapsible-if warning in `embedded/finish.rs`.
- Formatting: `rustfmt --edition 2021 --check` across touched files reports the repository's pre-existing baseline diffs (e.g. ask.rs/main.rs/tests.rs import/line wrapping unrelated to this task); no repo-wide rustfmt rewrite was applied, and new code follows surrounding style.
- Interactive smoke: a ConPTY script driven through `pywinpty` and the existing `gepty` harness against a local stub provider, with isolated temporary config and session directories under a task-owned `~/.gev/pro-smoke-*` root (app created the private session root, removed at end; no `--no-sfx` used):
  - `gev pro`: reached `> ` prompt; before first input there were zero provider requests and zero `turn_start` events; bracketed-paste multiline stayed in the editor without submitting; Enter produced one answer, returned to the prompt, and recorded exactly one `turn_start` with question `first line\nsecond line`; Ctrl+C on empty prompt exited 0.
  - `gev pro "task one"`: ran turn 1 (question `task one`), showed the answer and returned to `> ` prompt; a submitted `follow up` line ran turn 2 in the same session (`task one`, `follow up`); Ctrl+C exited 0.
  - `gev q --longer`: exited 2 with stderr containing both `--longer` and `gev pro`; stub received zero requests.
  - `gev --help` / `gev --help-all`: both show `gev pro`, `gev pro "task"`, and `agent session, keep asking`; neither shows `--longer`.
- Test justifications: parser tests are pure and pin the required pro forms, unknown-flag-as-usage-error, and removed-flag pointer without touching config/network; the quoted-pro binary test pins the first-argument routing trade-off; the no-initial loop test uses the existing reader seam to prove no request/turn exists at first prompt read and that standing shell opt-out leaves no shell tool; the updated loop tests pin two-turn recording/empty-line skip and shell/profile schedule gates after the single-loop change.

## Left over

- Full test suite and CI were not run/polled per assignment. Unrun targets include the rest of `cli` unit/integration suites beyond the focused filters above (and other packages).
- Physical Windows Terminal look/feel and real-key typing are Jojo's gate; only the ConPTY (Windows Terminal pseudo-console engine) interaction smoke was run.
- `--` convention nuance recorded: single-dash-leading prompt after `--` is accepted (`gev pro -- -task`); double-dash-leading prompt after `--` remains a usage error under the existing parser, not newly invented syntax.
- Scratch smoke script was disposable task-owned scratch and removed after the run; no task-owned scratch remains.
- Pre-existing untracked `?? .gev/` left untouched.

## Original prompt
