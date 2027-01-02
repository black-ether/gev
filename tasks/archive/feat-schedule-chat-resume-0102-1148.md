Agent: pi
Start time: 2027-01-02 11:48 +0800
End time: 2027-01-02 11:57 +0800

- Outcome: Schedule tool guidance is rewritten, and --longer/chat and recorded-session resume loops now attach a schedule submitter under the same profile schedule_tool and --no-shell gates as one-shot asks. Chat and resume advertise schedule when allowed, omit it when schedule_tool=false or --no-shell, and submitted jobs inherit the recorded session id when a logger is attached. Committed and pushed on feat/edit-native-cli.

## Requirements checklist

- [x] Rewrite schedule tool description in ai/src/client/protocol.rs; keep dialect interpolation; update tests asserting description
- [x] Attach submitter in chat/resume loop respecting profile schedule_tool and --no-shell, same gates as one-shot; origin linkage from recorded session
- [x] Necessary tests: trigger guidance, chat/resume advertises schedule allowed, absent when schedule_tool=false or --no-shell; Windows-native named suites once covering every touched test target
- [x] Commit and push on feat/edit-native-cli

## What changed

- `ai/src/client/protocol.rs`: rewrote the schedule declaration description with trigger guidance (delayed execution, recurring tasks, periodic monitoring, work continuing after session/terminal close; no sleep loops/background processes/external schedulers; immediate work uses shell; gev notify fallback; detached jobs; self-contained prompts; keyed agent interval/max_runs), keeping dialect interpolation ("a {dialect} command") for the shell-aware declaration and trigger guidance on the plain tada-only declaration.
- `cli/src/chat.rs`, `cli/src/embedded.rs`: threaded an optional schedule submitter into `run_plain_loop`, `run_shell_loop`, `ShellChat::start`, and `run_ask_longer_with_reader`; both plain and shell chat ownership paths attach it to the session before driving turns. Chat creates the submitter only when `allow_schedule && cfg.schedule_tool`.
- `cli/src/prepare.rs`: passes the invocation schedule gate into `run_ask_longer` instead of bypassing chat schedule setup.
- `cli/src/session_cmd.rs`: resume creates/attaches a schedule submitter when not `--no-shell` and the effective profile allows `schedule_tool`, using the prepared shell scope so command/agent jobs work. The existing logger attach/recorded session supplies `origin_session_id` through the shared native schedule submission path.
- Tests: `ai/tests/ai_native_wire.rs` asserts the new description guidance and dialect command; `cli/src/tests.rs` covers --longer plain/shell/profile/no-shell schedule advertisement; `cli/tests/cli_ask.rs` covers resume default, -a, shell-off plain profile, --no-shell, and schedule_tool=false.

## How

- Schedule submitter construction stays at the host boundary using `daemon::schedule_submitter`, matching one-shot gates: explicit `--no-shell` suppresses it, while a profile that merely disables shell capability can still advertise the plain tada-only schedule tool; profile `schedule_tool=false` suppresses it.
- Chat loops attach the submitter to the single reused Driver/EmbeddedOwner session, so native `tools_available` advertises schedule and `advance_schedule` reads the attached logger's session id for origin linkage. Resumed sessions have their existing logger attached before the loop; new recorded chat sessions get the logger attached on the first drive before the turn is sent.

## Verification

Windows native only; default parallel harness; each named suite run once against the working tree.

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 817 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire`: exit 0; 26 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 334 passed, 0 failed, 3 ignored (existing harness ignores).
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask`: exit 0; 47 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes daemon_refuses_a_model_shell_job_after_its_profile_disables_shell -- --exact`: exit 0; 1 passed, 0 failed (targeted dialect-description assertion in existing suite).
- `cargo check --manifest-path ai/Cargo.toml --all-targets`: exit 0.
- `cargo check --manifest-path cli/Cargo.toml --all-targets`: exit 0.
- `git diff --check`: exit 0.
- Not run: Linux/macOS verification; TUI suites (no dependency or API change); full cli_pipes suite (only the affected existing description assertion was run).

## Left over

No task-owned scratch remains. Working tree clean after the closing commit; branch pushed to origin.

## Original prompt


Follow Flowork. Branch feat/edit-native-cli.

1. Schedule tool description rewrite in ai/src/client/protocol.rs:
"Use this tool for delayed execution, recurring tasks, periodic monitoring, and work that must continue after the current session or terminal closes. Do not implement these tasks using sleep loops, background processes, or external schedulers. For immediate work, use shell directly. Actions: notify the user, run a command for deterministic work, or run an agent prompt when a later turn needs judgment. If the requested feedback channel is unavailable, use gev notify and tell the user; do not silently substitute. Jobs run detached in the submitting directory without a terminal. Agent prompts must be self-contained. Agent turns using stored provider keys require an interval with max_runs. Set max_runs to 1 to run once."
Keep dialect interpolation where needed. Update tests asserting description.

2. Schedule support in resumed/chat sessions: currently --longer/chat/resume loop never attaches submitter, schedule not advertised there (shell+edit are). Attach submitter in chat loop respecting profile schedule_tool setting and --no-shell, same gates as one-shot. Origin linkage from recorded session.

Tests: only necessary — description contains trigger guidance, chat/resume advertises schedule when allowed, absent when schedule_tool=false or --no-shell. Windows-native named suites once, cover every test target touched.

Report commits, files, test counts. push when done.
