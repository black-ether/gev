Agent: gev agent
Start time: 2027-01-02T18:42:26+08:00
End time: 2027-01-02T19:04:47+08:00

- Outcome: done — `gev pro` and `gev session resume` now discover and inject AGENTS.md project instructions (global first, then repo root to cwd), announce loaded files on stderr, and record their paths and byte sizes; one-shot asks never load them; the `agents_md = "on"|"off"` profile toggle defaults on and disables discovery/injection/announce. Branch `feat/agents-md-injection` off `feat/pro-subcommand` @ `8bc2343` pushed, not merged. Focused tests, compile, clippy/fmt checks and isolated ConPTY/stub smoke pass.

## Requirements checklist

- [x] Branch `feat/agents-md-injection` created off `feat/pro-subcommand` tip; pushed when done, not merged
- [x] Discovery: cwd walk up to repo root (`.git`) or filesystem root; every AGENTS.md on that path; global `~/.gev/AGENTS.md` first, then outermost→nearest cwd file (full file, no cap/truncation)
- [x] Injection: appended to the host system prompt as a clearly delimited `<agents_md path="...">…</agents_md>` block per file, headed with its source path; shell tool description untouched
- [x] Announce: one stderr line at session start when anything loaded (`gev: loaded AGENTS.md (N files, 4.1k)`); nothing when none; quiet mode suppresses it
- [x] Recording: new pro sessions record `agents_md` paths/bytes in the `session_start` record; resume records an additive `agents_md_loaded` event with paths/bytes; content stays only in the recorded request payload
- [x] Profile toggle `agents_md = "on"|"off"` wired through Profile parse/render/edit, ProfileChanges, AiConfig resolution and the shared settings registry (default on); off means no discovery, no injection, no announce
- [x] Missing/unreadable/non-UTF8/non-file entries skipped and session start never fails; symlinks followed as ordinary file reads; CLAUDE.md not read; one-shot asks never load AGENTS.md; resume reloads current files
- [x] Tests: nested repo discovery root→leaf + stop at repo root, global first, no-repo walk, none found, skip bad entries; injection delimiters/paths/order; profile toggle parse/resolve/gate; one-shot no injection; profile off none; quiet suppresses announce; unreadable file pro start succeeds; resume reloads changed file + records event; each justified below
- [x] Verification: focused tests + compile + fmt/clippy per repo convention + isolated smoke (pro announce/injection order, one-shot none, profile off none); full suite and CI not run/polled per assignment

## What changed

- `cli/src/agents_md.rs` (new): `load`/`load_from` discovery (`~/.gev/AGENTS.md` first, then cwd ancestors reversed up to the `.git` repo root or filesystem root), skipping missing/directory/unreadable/non-UTF-8 entries; `system_prompt` delimited-block formatter; `announce_line`; `recording_json` (paths and byte sizes only). Unit tests cover discovery, injection, announce, skipping and profile gating.
- `cli/src/main.rs`: registered `agents_md` module.
- `cli/src/chat.rs`: pro computes instructions from `cfg.agents_md`, builds the host system prompt, prints the announce line unless quiet, and passes `agents_md` recording metadata into the shell loop/ShellChat.
- `cli/src/embedded.rs`: `ShellChat::start` accepts optional recording extra and forwards it to the driver's `session_start` extra.
- `cli/src/session_cmd.rs`: resume reloads current AGENTS.md files, builds the system prompt, emits `agents_md_loaded` on the attached logger, prints the announce line unless the profile is quiet, and passes the prompt into the shell loop.
- `ai/src/client/config.rs`: `AiConfig.agents_md` and `DEFAULT_AGENTS_MD = true`; set in both config constructors.
- `ai/src/profile.rs`: `Profile.agents_md` (`on`/`off` parse/render), `ProfileChanges.agents_md`, edit/update wiring, and `apply_limits` resolution.
- `ai/src/settings.rs`: `agents_md` registry row (`Model` group, `on`/`off` pick), default/template/state/set/reset wiring and registry coverage test key.
- `ai/src/ailog.rs`, `ai/src/ailog/embedded.rs`, `ai/src/ailog/embedded/state.rs`: additive `agents_md_loaded` logger event (sync and embedded storage).
- `cli/src/profile_cmd.rs`: profile capture includes `agents_md`.
- `cli/tests/cli_ask.rs`: binary tests for pro injection/order/announce/recording, quiet announce suppression, one-shot no injection, profile off no injection, unreadable file skip, and resume reload + record event.
- `ai/tests/ai_client.rs`, `ai/tests/ai_native_wire.rs`, `tui/src/app/tests.rs`: added the new `AiConfig` field to full config literals.
- No user-facing docs were created or modified.

## How

- Discovery is a pure cwd/home walk: collect the global file, walk cwd upward collecting ancestors until a directory containing `.git` (inclusive) or the filesystem root, reverse ancestors (outermost→nearest) and read each `AGENTS.md`. `metadata` follows symlinks; any `metadata`/`read`/UTF-8 failure is skipped. Duplicate exact paths are loaded once.
- Injection appends one `<agents_md path="...">\ncontent\n</agents_md>` block per file to the CLI host prompt (`CLI_SYSTEM_PROMPT`), separated by blank lines; `gev-ai`'s existing `compose_layers` still places the profile's `system_prompt_extra` before it. No shell tool description change.
- Announce is one line computed from loaded count and total bytes (1024-based `k`/`M` display, `b` under 1k), printed once at pro/resume start when non-empty and not quiet.
- Recording: new pro runs merge `{"agents_md":{"files":[{"path","bytes"}],"total_bytes"}}` into the `session_start` host extra (existing `Recording::set_extra` path); resume appends a dedicated additive `agents_md_loaded` event with the same fields after reopening the log. File content is never copied into events (it is already in the request payload).
- Profile toggle uses the existing on/off strict profile parser/settings store patterns; resolved into `AiConfig.agents_md`; both pro and resume gate discovery on it.

## Verification

- Compile: `cargo check --manifest-path ai/Cargo.toml --all-targets`; `cargo check --manifest-path cli/Cargo.toml --all-targets`; `cargo check --manifest-path tui/Cargo.toml --all-targets`; `cargo build --manifest-path cli/Cargo.toml` — all clean (existing warnings only).
- Focused unit/integration tests:
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- agents_md::` — 9 passed (nested repo root→leaf + stop at repo root, global first, no-repo walk, none found, non-UTF8/directory skip, toggle off, injection format/order, announce count/size, profile parse/resolve/gate).
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- pro_ session_cmd::tests chat::tests` — 11 passed (existing pro loop/recording/schedule/chat/resume shell-rule tests after the signature/flow changes).
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- config_cmd::tests profile_cmd::tests` — 20 passed (settings list/set/reset and profile capture/show with the new key).
  - `cargo test --manifest-path cli/Cargo.toml --bin gev -- config_ui::tests` — 30 passed (settings page population/rendering after the registry addition).
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask -- agents_md unreadable_agents quiet_mode_suppresses` — 6 passed: pro nested repo injection order/announce/transcript session_start paths+sizes (no content), one-shot ask in repo has no injection/announce, profile off pro has none, unreadable (non-UTF8) leaf skipped while pro starts and announces 1 file, quiet suppresses announce but keeps injection, resume reloads changed file and appends `agents_md_loaded` with path/bytes only.
  - `cargo test --manifest-path cli/Cargo.toml --test cli_ask -- resume_` — 7 passed (existing resume suite + the new reload test).
  - `cargo test --manifest-path ai/Cargo.toml --lib -- settings::tests` — 15 passed; `profile::tests` — 28 passed; `ailog::tests` — 22 passed.
- Justifications: discovery tests isolate cwd/home fixtures and pin repo-root stopping, global-first ordering, no-repo root walk, absence and skip behavior; injection test pins the required delimiters + source paths + outer-before-near order without pinning whole-prompt text; profile test pins parse validation, omitted-on default, off resolution and that off gates loading; binary tests pin the stated end-to-end contracts (pro order/announce/record, one-shot none, profile off none, quiet suppression, unreadable skip without start failure, resume reload + event) against a local blocking stub; existing pro/resume/settings suites pin no regressions in shared paths.
- Formatting: `rustfmt --edition 2021` applied to new `cli/src/agents_md.rs` and the appended `cli/tests/cli_ask.rs` section; `--check` on modified files still reports the repository's pre-existing baseline diffs (e.g. old import/line wrapping), with no remaining diffs in the new appended test section.
- Clippy: `cargo clippy --manifest-path ai/Cargo.toml --lib --tests` and `cargo clippy --manifest-path cli/Cargo.toml --all-targets` exit non-zero only on pre-existing denied `clippy::never_loop` in untouched `ai/src/session.rs:2868` and `cli/src/daemon.rs:2816`; no clippy error in touched files (`run_shell_loop` carries the existing `too_many_arguments` warning pattern).
- Smoke (isolated HOME/USERPROFILE, `GEV_CONFIG_DIR`, `GEV_AI_LOG_DIR` under private `~/.gev/agents-md-smoke-logs`, `GEV_TMP_DIR`, local stub provider, `sfx = "off"` in isolated config, no `--no-sfx`; scratch root and logs removed after):
  - `gev pro --no-shell` in a temp repo (`work/.git`, root + `sub/` AGENTS.md) driven through ConPTY/pywinpty: prompt shown, one turn answered `STUB-OK`, stderr/screen showed `gev: loaded AGENTS.md (2 files, …)`, stub system message carried two `<agents_md path=…>` blocks with root marker/path before leaf marker/path, `session_start` recorded both paths and file sizes, Ctrl+C exited 0.
  - `gev --no-shell --no-log "one shot question"` in the same repo: exit 0, `STUB-OK`, no announce, stub system message had no `<agents_md` and no marker text.
  - `gev pro --profile off --no-log "off question"` in the same repo: exit 0, `STUB-OK`, no announce, stub system message had no `<agents_md` and no marker text.

## Left over

- Full test suite and CI were not run or polled per assignment; unrun targets include the remaining `ai`, `cli`, `tui` tests outside the focused filters above.
- Linux/macOS execution was not run on this Windows host; the code paths are platform-neutral and compile checks pass, but only Windows tests/smoke were executed.
- Resume announce suppression under a quiet profile is implemented (`prepared.config.quiet`) but was not separately smoke-tested; pro quiet suppression is tested.
- Physical terminal look/feel remains manual; the pro smoke used the Windows ConPTY engine via pywinpty.
- Task-owned smoke script, env and private log dir were removed; pre-existing untracked `?? .gev/` left untouched.

## Original prompt
