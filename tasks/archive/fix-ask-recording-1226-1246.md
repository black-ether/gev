Agent: Pi
Start time: 2026-12-26 12:46 +0800
End time: 2026-12-26 12:51 +0800

- Outcome: Fixed CLI embedded recording so empty environment/config destinations count as unset and fall through to ~/.gev/sessions, and shell-enabled asks warn instead of silently staying Off.

## Requirements checklist

- [x] Embedded ask with effective SHELL records by default; resolution: non-empty GEV_AI_LOG_DIR, non-empty ai.toml log_dir, then ~/.gev/sessions.
- [x] Empty env/config values count as unset and fall through (including log_dir = ""), with no silent disable/no-directory state.
- [x] Unresolvable destination or recorder creation failure warns on stderr on default path too.
- [x] --log keeps explicit recording meaning; editor opt-in unchanged; prefer CLI recording setting layer.
- [x] Update CLI help text documenting log_dir = "" disable.
- [x] Unit tests pin new resolution including default-path warning state; update existing resolution-matrix tests encoding silent-Off.
- [x] Verify Windows natively: cli tests, gev-ai lib, se1_shell, se1_embedded_log, cli_pipes once each; report counts and exit codes.
- [x] Commit on feat/parallel-execution above 9ee9e67; leave tree clean; no push; archive task record.

## What changed

- `cli/src/recording.rs`: CLI embedded `Setting::resolve` now treats `ConfiguredLogDir::Disabled` (empty/blank `log_dir`) as unset and resolves `~/.gev/sessions`, alongside `Unspecified`; empty `GEV_AI_LOG_DIR` was already ignored by the shared resolver. Default-path `MissingDirectory` therefore warns instead of returning `Off`.
- `cli/src/recording.rs` unit tests: updated the resolution matrix for empty config values and added a focused test covering shell-enabled CLI asks with empty config/env, non-empty env/config precedence, explicit `--log`, and the no-home warning state on the default path.
- `cli/tests/cli_ask.rs`: updated the old explicit-disable expectations so empty `log_dir` with `--log` and with `-a` records under `~/.gev/sessions` and warns neither.
- `cli/src/tests.rs`: pinned the updated help wording.
- `cli/src/main.rs`, `README.md`, `ai/src/client/config.rs`: replaced the old `log_dir = ""` disable instructions with the empty-value fall-through behavior.
- Shared `ai/src/ailog.rs` resolution behavior and editor/daemon opt-in behavior were left unchanged.

## How

- Kept the shared `configured_log_dir_with` contract (used by the editor's explicit destination and by `resolve_log_dir`) untouched, and changed only the CLI embedded recording setting layer.
- In the CLI setting, both `Disabled` and `Unspecified` now select `paths::sessions_dir_with(get)`, so every empty value falls through and `MissingDirectory { explicit: false }` carries the existing warning state for default-enabled shell asks.

## Verification

Windows native only; no WSL/Linux commands run. Each named suite was run once.

- `cargo test --manifest-path cli/Cargo.toml --bin gev`: runner exit 0; 191 passed, 0 failed, 3 ignored (includes the recording resolution tests and help gate).
- `cargo test --manifest-path ai/Cargo.toml --lib`: runner exit 0; 680 passed, 0 failed, 0 ignored (plus child helper invocations each passing).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: runner exit 0; 84 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: runner exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: runner exit 0; 53 passed, 0 failed, 0 ignored.

## Left over

- Not pushed or merged (authorization not requested).
- The `cli_ask` integration target was updated in tree but was outside the fixed verification suite list and was not run on Windows; Linux verification remains separate.

## Original prompt


Fix: -a asks must record to ~/.gev/sessions — implementation prompt for Pi
Base: feat/parallel-execution at 9ee9e67.

Fix the embedded-ask recording resolution in gev. The defect, from a real run: gev -a "…" on a configuration whose ai.toml sets log_dir = "" produced no log and no warning — the empty string silently disabled recording, and the run is unrecoverable. gev --log -a "…" on the same configuration warned that no log directory is configured. A shell-enabled ask must not be able to lose its log silently.
The behaviour after this fix:
An embedded ask with effective SHELL (every -a invocation, or a profile with shell on) records by default. The destination resolves in this order: a non-empty GEV_AI_LOG_DIR, then a non-empty log_dir in ai.toml, then ~/.gev/sessions.
An empty value counts as unset at every step of that chain. In particular, log_dir = "" no longer disables default recording and no longer produces the "no log directory is configured" state: it falls through to ~/.gev/sessions.
If the directory still cannot be resolved (no home directory) or the recorder cannot be created, the run warns on stderr — the existing "asking without logging" warning — on the default path too, not only when --log was passed. A shell-enabled ask either records or says why it didn't; it never stays silent.
--log keeps its current meaning (explicit recording for any ask). Hosts that require opt-in recording (the editor) are unchanged: this fix is scoped to the CLI embedded recording setting (cli/src/recording.rs and, if needed, how it interprets the shared directory resolution — check the other callers of configured_log_dir_with before changing any shared behaviour, and prefer changing the CLI setting layer).
Update the user-facing text that documents the old behaviour (the log_dir = "" disable instructions in the CLI help) to match.
Tests: pin the new resolution in the recording setting's unit tests — shell-enabled Cli ask with log_dir = "" resolves to the sessions directory; empty env var is ignored the same way; a non-empty env or config directory still wins; the unresolvable case yields the warning state on the default path, not Off. Update the existing resolution-matrix tests that encode the old silent-Off behaviour rather than working around them.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Commit on feat/parallel-execution on top of 9ee9e67; leave the tree clean; do not push unless asked.
Verification scope — firm rule, no exceptions. Run tests on Windows natively only. Do not run any test, build, or verification under WSL or any Linux environment — Linux verification is handled separately (Ether's VM and CI) and is not part of your work, however relevant it looks. Run only these suites, once each: the cli crate's tests (the crate containing recording.rs), gev-ai lib, se1_shell, se1_embedded_log, cli_pipes. Report per-suite counts with the runner's own exit codes. If a named test cannot run on Windows, or a failure looks Linux-specific, report it as not run and move on — do not switch environments to cover it.
