# M1a — Persistent Session Recording Storage

- Agent: Pi
- Started: 2026-12-18T12:14:20+0800
- Completed: 2026-12-18T12:19:41+0800

## Report

- Outcome: done — implemented, locally verified and committed on `shell-execution`. Not pushed.
- What changed:
  - Added `ai/src/paths.rs::data_dir_with` / `sessions_dir_with` (`<home>/.gev` and `<home>/.gev/sessions`) using the existing `HOME` → `USERPROFILE` → `HOMEDRIVE`+`HOMEPATH` chain; deliberately independent of `GEV_CONFIG_DIR`.
  - Reworked `ai/src/ailog.rs` destination resolution into explicit-override and requested-recording paths: `resolve_explicit_log_dir[_with]` (editor opt-in) and `resolve_log_dir[_with]` (requested recording, falling back to `~/.gev/sessions`).
  - `ai/src/client/config.rs` now distinguishes an absent `log_dir` from an explicitly empty/blank `log_dir`, preserving explicit disable.
  - CLI/embedded/daemon `--log` requests now resolve the default persistent root when no override exists; the editor still enables recording only on an explicit env/config destination and never automatically.
  - Added focused tests for default root, override precedence, explicit disable, editor/CLI/daemon consistency, concurrent isolation, lazy creation, and initialization failure; source comments updated.
- How: see the exact storage contract below.
- Verification:
  - `cd ai && cargo test` — all suites passed (lib 368, `ai_session` 16, `se1_shell` 44, remaining integration suites passed; doc-tests 0).
  - `cd cli && cargo test --test cli_ask` — 14 passed, 0 failed (includes default root, overrides/disable, initialization failure).
  - `cd cli && cargo test --test cli_pipes` — 47 passed, 0 failed (includes embedded+daemon default-root consistency, existing daemon/log tests).
  - `cd cli && cargo test --test cli_command command_logging_is_opt_in_only` — 1 passed; `cargo test --bin gev` — 165 passed, 1 pre-existing platform-sensitive flake (`displaced_editor_matching_neither_side_is_left_alone`, AlreadyExists) which passed immediately when rerun alone.
  - `cd tui && cargo test --lib` — 744 passed, 0 failed (includes editor logging off/override/precedence tests).
  - `git diff --check` clean. No WSL or CI run; commit is local only.
- Storage contract for gevh:
  - Canonical default recording root: `<home>/.gev/sessions`, where `<home>` uses the existing home chain `HOME`, else `USERPROFILE`, else `HOMEDRIVE`+`HOMEPATH`. `GEV_CONFIG_DIR` does not move this root. No directory is created by resolution.
  - Configuration precedence for a requested recording:
    1. `GEV_AI_LOG_DIR` when set to a non-empty (after trim) value — explicit path override, beats everything below.
    2. `ai.toml` `log_dir` when present and non-empty (after trim) — explicit path override.
    3. `ai.toml` `log_dir` present but explicitly empty/blank — recording disabled even when requested.
    4. No `log_dir` key and no env override — canonical `<home>/.gev/sessions`.
    Blank/empty `GEV_AI_LOG_DIR` is ignored (does not override `log_dir` and does not disable the default).
  - Request semantics: CLI embedded and daemon `--log` request recording; without `--log` recording is Off even when overrides/default exist. Editor recording is opt-in only when `GEV_AI_LOG_DIR` or non-empty `ai.toml log_dir` is configured; absent destination means Off (never auto-enabled), and explicit empty `log_dir` also keeps it Off.
  - Directory structure (unchanged): `<resolved-root>/<YYYYMMDD-HHMMSS>-<native-session-id>/` containing `events.jsonl` (one JSON record per event, every record carries `ts`, native `session_id`, `kind`; existing `metadata_update`/`repository_update` and sidecar references unchanged) and `payloads/` (request/response/retrieval sidecars with existing structural/text redaction). Session identities, formats, metadata, sidecars, and credential redaction are untouched; existing recordings are never moved, rewritten, or deleted.
  - Creation/failure: only an actually initialized logger creates the session directory and `payloads/`; logger creation failure returns no logger, CLI/daemon warn and proceed unlogged, editor stays unlogged, credential resolution is skipped on creation failure (E1), and inference continues. Failed writes remain best-effort and counted.
- Compatibility limitations / decisions:
  - The editor currently has no flag/settings path to request recording with the default destination without naming one; its existing opt-in (`GEV_AI_LOG_DIR` or non-empty `log_dir`) is preserved. The default root is exercised by CLI/daemon `--log` requests.
  - Non-empty `GEV_AI_LOG_DIR` still overrides an explicit empty `log_dir` per existing env precedence.
  - Daemon wire protocol is unchanged: the client resolves the destination (including the default root) and sends the existing absolute `Logging::Directory` path, so the client's resolution wins over the daemon's own HOME if they differ.
  - Relative overrides continue to resolve against the process working directory at launch; no `~` expansion was added.
  - If no home directory and no override resolve, a `--log` request warns and asks unlogged.
- Implementation locations: `ai/src/paths.rs`, `ai/src/ailog.rs`, `ai/src/client/config.rs`, `cli/src/ask.rs` (via the shared resolver already used by `cli/src/session_driver.rs`), `tui/src/app/ai_panel/conversation.rs`, `cli/tests/cli_ask.rs`, `cli/tests/cli_pipes.rs`, `tui/src/app/tests/ai_chat.rs`.
- Left over: none in scope. The unrelated `cli` bin test flake noted above is pre-existing and unchanged.

## Original prompt (verbatim)

# M1a — Persistent Session Recording Storage

Repository: `gev`

Expected checkout: `C:\Users\ncode\scripts\gev`

## Repository guard

Verify the repository root, current branch and Git status before making changes.

If the current repository is not gev, stop immediately. Do not switch repositories automatically or modify the sibling gevh repository.

Follow AGENTS.md.

## Background

gev and gevh currently store temporary artifacts in numerous directories under the operating system's temporary directory. More importantly, gevh-managed gev recordings can also be stored there through `GEV_AI_LOG_DIR`.

We are consolidating application data under `~/.gev` ahead of eventual gev/gevh integration.

## Objective

Establish `~/.gev/sessions/` as the canonical default persistent recording root for gev.

## Requirements

- Inspect the existing gev home resolution, recording configuration and logger initialization.
- Use the persistent session root consistently across editor, embedded CLI and daemon execution where recording is supported.
- Preserve explicit `GEV_AI_LOG_DIR` and `log_dir` overrides and their existing precedence.
- Preserve explicit recording-disable behavior.
- Logging must remain optional and must not become enabled automatically.
- When logging is requested without a custom destination, use the canonical persistent recording root.
- Preserve native session identities, existing recording formats, metadata events, sidecars and credential-redaction behavior.
- Create directories only when needed.
- Do not move, rewrite or delete existing recordings automatically.
- Handle unavailable or unwritable recording locations without disrupting inference, consistent with existing failure behavior.

## Verification

Add focused tests for:

- Default persistent recording location.
- Explicit destination overrides.
- Recording-disabled behavior.
- Editor, CLI and daemon consistency.
- Concurrent session directory isolation.
- Recording initialization failure.

Tests must not write into the actual user's recording directory.

## Report

Provide the exact resolved storage contract, configuration precedence and recording directory structure for the subsequent gevh implementation.

Identify any compatibility limitations.

Commit locally according to AGENTS.md. Do not push.

Update only the task record unless explicitly authorized otherwise.

Out of scope: temporary-test-directory consolidation, gevh changes, recording migration, cleanup UI and unrelated refactoring.

Stop after reporting.

## Checklist

- [x] Canonical `~/.gev/sessions/` default root via shared home resolution
- [x] Explicit env/config overrides and precedence preserved; explicit disable preserved
- [x] Optional logging (no automatic enablement; directories created only when needed)
- [x] Consistent editor/CLI/daemon resolution; native IDs, formats, metadata, sidecars, redaction preserved
- [x] Unavailable/unwritable locations degrade without disrupting inference
- [x] Focused tests: default, overrides, disabled, host consistency, concurrency isolation, init failure
- [x] Report storage contract, precedence, directory structure, compatibility limitations
