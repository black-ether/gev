# Repository map

Map at 2026-12-12, accepted CLI daemon G1. This repository has four standalone Cargo packages and three shipped executables. Builds share `target/`. Dependencies run from the CLI to `gev-ai` and from the editor to `gev-ai` and `rrg`.

## 1. CLI (`cli/`, package `gev-cli`, binary `gev`)

- `src/main.rs` routes commands, owns prompts and presentation, takes the `--file` snapshot, and optionally runs the `rrg` executable over a temporary copy. It checks the outline against the snapshot before assembling context. The CLI links `gev-ai`.
- `src/session_driver.rs` runs a one-shot `gev-ai::Session` and supplies the CLI's answer and diagnostic handling. Embedded calls use it directly.
- `src/daemon.rs` transports the CLI's initial message, document snapshot, and ordered session events. `gev --serve-ai` listens for `gev --backend daemon` using named pipes on Windows and Unix domain sockets on Linux and macOS. `src/daemon/` holds the native transport adapters. The resident process uses the same session driver and admits one keyless invocation at a time.
- `src/extensions/` and `src/extensions.rs` manage registry dispatch and extension lifecycle. `src/update/` and `src/update.rs` own managed install, update, rollback and recovery. The managed `gev-recover` is a copy of `gev`.

## 2. AI library (`ai/`, package `gev-ai`)

- `src/session.rs`, `src/context.rs`, and `src/retrieval.rs` own conversation history, context formatting, NEED, and the request lifecycle. Each host supplies a `HostDocument`.
- `src/client.rs` and `src/manage.rs` own provider configuration, selection and HTTP transport. `src/gevcard/` and `src/gevcard.rs` handle credentials.
- `src/paths.rs` resolves the shared config root. `src/aistate.rs` and `src/persist.rs` implement the AI state slice and shared locked transactions. `src/ailog.rs` writes research logs.

## 3. Editor (`tui/`, package `gev`, binary `gev-editor`)

- `src/app.rs` and `src/app/ai_panel.rs` own editor input, rendering and the AI panel. `src/ai.rs` adapts the `rrg` outline and editor state to the embedded `gev-ai` engine.
- `src/model.rs`, `src/outline.rs`, and `src/comments.rs` build the view. `src/edit.rs` owns buffer edits and guarded saves. `src/state.rs` shares the state transaction machinery with `gev-ai`.

## 4. Outline engine (repo root, package and binary `rrg`)

- `src/tier1.rs` through `src/tier3.rs` produce the structural outline using tree-sitter, profiles, and generic fallback. `src/model.rs` owns the section representation. `src/cli.rs` and `src/output.rs` expose text and JSON output.

## 5. Verification and packaging

- `.github/workflows/test.yml` runs package and dependency-boundary tests on Windows, Linux, and both macOS architectures. `scripts/release/` and `scripts/install/` own release packaging and the installer entry points.
- `scripts/measure-cli-daemon.py` measures CLI process modes against a local deterministic provider. Package fixtures also exercise actual provider request bytes and the CLI's snapshot and log contracts.

## Current acceptance and limitations

The docs-tool-names, editor-scroll, editor-selection, and CLI daemon G1 tasks were accepted by the user on 2026-12-12 and are in `tasks/archive/`. CLI daemon E1 accepted with all 12 CI jobs passing; native Windows user checks also passed. Embedded remains the default: neither the benchmark nor the user comparison established a meaningful latency benefit.

The daemon slot remains occupied until a cancelled HTTP worker exits, potentially until the 600 s global timeout. `Finished` can precede log finalization; admission of the next request guarantees the previous session log is finalized. Deferred robustness, transport-coverage and measurement limitations remain in `tasks/archive/2026-12-12-cli-daemon/evaluation.md`.
