Agent: Pi (DeepSeek-V4.1-Flash-1214)
Start time: 2026-12-28 20:44:07 +0800 CST
End time: 2026-12-28 21:19:37 +0800 CST

- Outcome: Implemented all seven config follow-up items through the shared settings registry and store, with lazy non-blocking context-window detection, profile-driven timeout/recording/temperature/display settings, updated CLI flags and surfaces, and passing required Windows verification except the known pre-existing se3_embedded interrupt-guard timing failure.

## Requirements checklist

- [x] Registry-backed settings for context window, shell timeout, recording, temperature, markdown, quiet; no parallel definitions
- [x] Context window setting + ai.toml [[models]] span-edit set/unset, declared/detected/not-declared source in list
- [x] Lazy context-window detection on session start (non-blocking), field fallbacks, Ollama trained/loaded min, cache with detected comment, no manual overwrite, failure retry/no ask failure
- [x] Inactive context note once at group level in config list and reusable frontend state semantics
- [x] Default-profile system prompt warning in config set/list under default without changing composition
- [x] Shell timeout setting default 300 and flow to embedded/daemon/editor shell execution paths
- [x] Recording setting + --no-log/--log overrides; shell decoupled; quiet receipt omits missing log path; resume semantics unchanged
- [x] Temperature setting (smaller registry change noted), absent default byte-identical requests, present on embedded/daemon/editor routes
- [x] Markdown/quiet defaults with per-invocation overrides; pipes/redirects/NO_COLOR unchanged
- [x] Tests for each item and registry parity; required Windows suites and cli test targets run once each
- [x] Commit task-owned changes; archive record; clean working tree

## What changed

- `ai/src/settings.rs`: added the six registry definitions (`context_window`, `temperature`, `shell_timeout_seconds`, `recording`, `markdown`, `quiet`), `Scope::Model`, `Source::{Declared,Detected,NotDeclared}`, `Kind::Float` (canonical validated decimal text — the smaller registry change), `group_status_note`, context-window set/unset through `[[models]]`, and `cache_detected_context_window` under the same locked transaction.
- `ai/src/spanwrite.rs`: added span-preserving `upsert_model_metadata` / `remove_model_metadata` for `[[models]]`, including `# detected <date>` comments and manual-entry precedence.
- `ai/src/client/{config,models,protocol}.rs`: config fields for temperature/timeout/recording/markdown/quiet/config path, detected metadata marker, `/models` field fallbacks (`context_length`, `max_model_len`, `top_provider.context_length`), and conditional temperature request field.
- `ai/src/context_window.rs` (new): non-blocking detection fetch logic with Ollama `/api/show` + `/api/ps` minimum and unit tests.
- `ai/src/session.rs`, `session/native.rs`, `session/segments.rs`, `session/detection_tests.rs`: spawn/absorb detection at session start, arm from next round, one-time stats note, timeout field at shell preparation, lazy detection tests.
- `ai/src/profile.rs`: new profile fields, strict validation, render/edit/apply, effective default-profile loader; profile-scoped runtime settings flow into `AiConfig`.
- CLI: `config_cmd` context sources/group note/default warning; `profile_cmd` group note; `prepare`/`daemon`/`tui` effective profile resolution and config path; `ask`/`main`/`prepare`/`chat`/`command` flags `--no-log`, `--markdown`, `--no-quiet` and profile defaults; `recording` decoupled from shell; `help` rows; quiet log-path clearing; tests in `cli_ask`, `cli_model`, unit tests and updated fixtures for default recording.

## How

All new settings are registry definitions. Manual `context_window` set/unset edits the effective profile pair's `[[models]]` entry in place or appends/removes the block with span discipline; detection cache uses the same persistence lock and refuses to overwrite an existing entry. Detection runs on a worker with existing HTTP auth/redirect discipline, returns the minimum of all known Ollama values, applies to the session only after a successful fetch, and never blocks round 1. Failure produces one `TurnSummary.context_note` rendered in the stats line and is not retried until a new Session. Recording resolution is profile-driven with invocation overrides, independent of shell capability; profile defaults for markdown/quiet are applied before per-invocation flags. Shared `AiConfig` propagation gives timeout/temperature to embedded, daemon and editor session paths.

## Verification

Required Windows runs (default parallel harness, `--no-fail-fast`), each suite/target run once after the final code changes:

- `cargo test --manifest-path ai/Cargo.toml --lib --no-fail-fast`: **767 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --bin gev --no-fail-fast`: **268 passed, 0 failed, 3 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask --no-fail-fast`: **40 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command --no-fail-fast`: **11 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_delegate --no-fail-fast`: **26 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_model --no-fail-fast`: **6 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes --no-fail-fast`: **55 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_recovery --no-fail-fast`: **1 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test cli_setup --no-fail-fast`: **3 passed, 0 failed, 0 ignored**.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded --no-fail-fast`: **77 passed, 1 failed, 0 ignored**.

Failure verbatim from `se3_embedded`:

```
---- interrupt_guard_restores_the_previous_handler stdout ----

thread 'interrupt_guard_restores_the_previous_handler' (12920) panicked at tests\se3_embedded.rs:118:5:

thread 'child' (25216) panicked at tests\..\src\..\tests\support\se3_cases.rs:127:9:
assertion failed: start.elapsed() < Duration::from_secs(10)
```

This is the known pre-existing `interrupt_guard_restores_the_previous_handler` Windows timing failure at baseline `05c10d5`; the helper line is +1 from the baseline run because this task added the fixture's declared context window line to avoid unnecessary lazy detection during the SE3 fixture. Baseline evidence at `05c10d5` is recorded in `tasks/archive/feat-shared-settings-1228-1918.md` (same watchdog assertion at `se3_cases.rs:126`). All other required tests passed. Also verified `cargo check --manifest-path tui/Cargo.toml` succeeds. Test fixtures were updated for the intentional recording-default-on behavior and to route lazy `/models` probes separately from chat responses; new tests cover registry parity, context-window set/unset/cache/comment/source, detection field variants/absence/failure/Ollama min/non-blocking/round-2 arming/stats note, group-level inactive note, default-profile warning, timeout execution, recording profile/flags and quiet receipt, temperature bytes, and markdown/quiet flag resolution.

## Left over

- The pre-existing `se3_embedded::interrupt_guard_restores_the_previous_handler` Windows timing failure remains unfixed (known baseline `05c10d5`, reproduced in the earlier task record).
- No interactive `gev config` page or editor/gevh settings-page work was in scope for this follow-up.

## Original prompt


Follow Flowork

config follow-up: context window, timeout, recording, temperature, display defaults

Seven items on top of the settings core. All new settings go
through the registry in ai/src/settings.rs — no parallel
definitions. No new dependencies.

1. Context window: setting + lazy auto-detection
Checkpoint/collapse only arm when a context window is declared for
the profile's provider+model ([[models]] in ai.toml); today that
needs hand-editing, so compaction silently never runs.
New setting context_window (Model group, Int ≥ 1024), scoped
  to the profile's current provider+model pair. set writes or
  updates that pair's [[models]] entry in ai.toml (span-edit,
  comments preserved); unset removes the entry. list shows
  the value and source: (declared), (detected), or
  (not declared).
Lazy detection: when a session starts with no declared window,
  fire a /models fetch alongside round 1 — never block the
  first answer on it. Parse, in order: entry context_length,
  max_model_len, top_provider.context_length. For Ollama
  endpoints also /api/show (trained) and /api/ps (loaded);
  effective window is the min of what is known. On success:
  arm checkpoint/collapse from the next round, and cache by
  writing the [[models]] entry with a # detected <date>
  comment. On failure or absent field: stay inactive, note once
  in the stats line, retry next session.
Never guess a fallback window. A manual entry always wins and
  is never overwritten by detection.
Detection failure must not fail the ask. Detection writes must
  not race a concurrent config set (same locked transaction).
2. Inactive note once
config list repeats [inactive: no declared context_window …]
on all six Context rows. Print it once at group level; rows stay
clean. Same for any frontend rendering these states.
3. Default-profile system prompt warning
turn_system applies system_prompt_extra only for named
profiles, so a value in materialised profiles/default.toml
silently does nothing. config set/list under default must
warn that the system prompt only takes effect in a named profile.
Do not change the composition rule itself.
4. Shell timeout setting
shell_timeout_seconds (Shell group, Int 1–86400, default 300,
replacing the DEFAULT_SHELL_TIMEOUT_S constant as the source).
Profile value flows to every shell execution path (embedded,
daemon, editor preview where applicable). Timeout observation
text unchanged.
5. Recording switch
Profile setting recording (Pick on/off, default on) plus
--no-log per-ask flag overriding it. Recording decouples from
the shell route: shell-on + recording-off runs tools and writes
no session log; --log forces recording on for one ask.
--quiet receipt omits the log path when nothing was recorded.
Resume/--longer behaviour for unrecorded sessions unchanged
(they simply have nothing to resume).
6. Temperature
Profile setting temperature (Model group, 0–2, unset by
default). Unset sends nothing — request bytes identical to today.
Set sends temperature in the chat request on every route
(embedded, daemon, editor). Registry needs a float kind or a
validated text kind; pick the smaller change and note it.
7. Markdown/quiet defaults
Profile settings markdown (Pick on/off, default on) and
quiet (Pick on/off, default off). --raw/--quiet flags
override per invocation; add --markdown/--no-quiet only if
needed to override a profile default back. Pipes/redirects/
NO_COLOR behaviour unchanged.
Tests
Per item: registry parity still holds; set/unset round-trips;
context-window detection against stub /models (each field
variant, absent field, fetch failure, manual entry not
overwritten, cache written with comment, arms from round 2);
Ollama min(trained, loaded) via stub; inactive note appears
once; default-profile warning; timeout reaches execution
(short timeout kills a sleep, observation names it); recording
off writes no log while shell still runs, --no-log/--log
override both ways; temperature absent-by-default byte-identical
request, present when set; markdown/quiet defaults + flag
override.
Run on Windows, once each: ai lib suite, cli bin suite, and every
cli test target — cli_ask, cli_command, cli_delegate, cli_model,
cli_pipes, cli_recovery, cli_setup, se3_embedded. Report counts
per target and any failure verbatim; the se3
interrupt_guard_restores_the_previous_handler timing failure is
known pre-existing at baseline 05c10d5 — name it as such if it
recurs, anything else is new until shown otherwise.
