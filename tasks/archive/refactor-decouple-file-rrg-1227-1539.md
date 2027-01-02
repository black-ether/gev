Agent: Pi
Start time: 2026-12-27 15:39:49 +0800
End time: 2026-12-27 15:46:22 +0800

- Outcome: Decoupled the CLI `--file` path from rrg: it now unconditionally serves the snapshot as plain text with no rrg discovery, subprocess, JSON parsing, structural outline, snapshot temp file, hash mirror, or stderr notes. Removed `tree` and all outline rendering, including the daemon assembly `outline_text`; `view_text` is the header plus every line numbered and Full sends an empty outline plus the source. Updated current-behaviour docs and tests, added decoupling and preserved-rejection coverage, and recorded one local commit on `feat/parallel-execution`.

## Requirements checklist

- [x] Remove rrg discovery (`locate_rrg*`, `rrg_file_name`), both subprocess invocation variants, outline JSON parsing (`RrgSection`, `RrgOutline`, `parse_rrg_*`, `RrgOutcome`), `structural_doc`, the snapshot temp file, and the FNV-1a hash mirror (only consumer was the contract check).
- [x] Remove the tree field and everything rendering from it: `render_outline_text`, section-title logic, covered-line folding in `view_text`, and `outline_text` in the daemon assembly; `view_text` becomes header plus every line numbered.
- [x] Remove all rrg stderr notes; a `--file` ask is silent about structure like a piped document.
- [x] Keep snapshot semantics exactly: one read at invocation, binary/NUL and invalid-UTF-8 rejection with same messages and exit codes, `normalize_lines`, `language = file extension or text`.
- [x] Keep context policies View/Folded/Full and message assembly (now always plain document; Full empty outline plus source). Tui crate untouched.
- [x] Keep path-like guard and `KNOWN_EXTENSIONS` (comment updated; no longer outline-support list); keep piped-document behaviour, help text, daemon route behaviour beyond outline removal.
- [x] Update current-behaviour docs (`README.md`, `MAP.md`, `docs/ENGINEERING.md`) to plain text; archived/checkpoint docs and `docs/A9-PLAN.md` untouched; `docs/TECHNICAL.md` stated no CLI `--file` rrg contract to revise.
- [x] Delete tests for removed machinery (rrg discovery, outline parsing, hash mirror, snapshot temp, structural view/outline rendering).
- [x] Keep/adjust plain-document tests: source `--file` sends plain document with no rrg note even with fake rrg beside exe and on PATH; fail/garbage fake rrg never invoked and cannot affect the ask. Binary/invalid-UTF-8 rejection and piped-document tests green.
- [x] Run Windows-native tests only, each suite once (see verification note on reruns), every test target of touched package (cli: bin, `cli_ask`, `cli_command`, `cli_delegate`, `cli_model`, `cli_recovery`, `cli_setup`, `se3_embedded`, `cli_pipes`); Linux/macOS not run.
- [x] One commit on `feat/parallel-execution` including the Flowork task record; report commit SHA, files changed, lines removed, test results per target, deviations.

## What changed

- `cli/src/document.rs`: removed rrg imports/discovery, subprocess runners, JSON types/parsers, `RrgOutcome`, `structural_doc`, snapshot temp file, FNV-1a hash and `SnapshotParts.hash`; replaced with `snapshot_lines` and plain `SnapshotDoc` without `tree`; `view_text` emits header plus all numbered lines; Full passes an empty outline; updated `KNOWN_EXTENSIONS` and snapshot comments; removed snapshot-temp unit test.
- `cli/src/daemon.rs`: removed `Assembly.outline_text`, its construction in `request_from_turn`, and its use in Full (now empty outline); updated assembly comments.
- `cli/src/main.rs`: removed `render_outline_text` re-export.
- `cli/src/tests.rs`: removed FNV-1a, rrg JSON parsing/outline rendering, old structural folded-view and rrg discovery tests; kept line normalization and plain-document context tests; replaced folded-view test with plain all-lines-numbered view/Folded/Full assertions.
- `cli/tests/cli_pipes.rs`: removed snapshot-outline, rrg failure-class, handle-inheritance, stderr-flood, mutation and hash tests; simplified fake rrg to fail/garbage/record only; added source-file decoupling test with fake rrg planted beside exe and on PATH (both modes, no note, never invoked); adjusted Full/Folded/source/no-source/daemon snapshot tests to plain-document expectations; added binary and invalid-UTF-8 rejection tests for the preserved messages/exit 1.
- `README.md`, `MAP.md`, `docs/ENGINEERING.md`: updated current `--file` behaviour, architecture diagram/invariant, and engineering snapshot/subprocess/lightweight invariants to plain text and no rrg CLI contract.
- `tasks/archive/refactor-decouple-file-rrg-1227-1539.md`: task record.

## How

- `build_file_document` performs one `fs::read`, rejects NUL or invalid UTF-8 with the unchanged messages/exit 1, normalizes via `normalize_lines`, derives language from the lowercase extension or `text`, and returns a plain `SnapshotDoc`. No extension check or rrg call remains in the CLI path.
- The document model no longer carries a section tree. The plain view is header + `    {n}  {line}` for every line; View/Folded assembly is unchanged around that view; Full calls the shared builder with `""` outline and the whole-document target. Daemon `Assembly` carries only name/lang/header/view_text and Full likewise passes `""`.
- Tests keep fake rrg binaries only as inert planted decoys. They assert exit 0, exact answer stdout, no rrg stderr text, no fake output leakage, no invocation record, and plain numbered source lines in the wire body.

## Verification

Windows native only; no WSL/Linux commands, builds or tests were run. `cargo check --manifest-path cli/Cargo.toml --all-targets` exited 0 with pre-existing warnings only. Test targets were run separately, each full suite, against the final production changes:

- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 225 passed, 0 failed, 3 ignored (pre-existing ignored).
- `cargo test --manifest-path cli/Cargo.toml --test cli_ask`: exit 0; 36 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_command`: exit 0; 11 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_delegate`: exit 0; 26 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_model`: exit 0; 4 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_recovery`: exit 0; 1 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test cli_setup`: exit 0; 3 passed, 0 failed.
- `cargo test --manifest-path cli/Cargo.toml --test se3_embedded`: exit 101; 48 passed, 1 failed (`interrupt_guard_restores_the_previous_handler`, watchdog timeout in `se3_cases.rs:126`). This is the known pre-existing non-interactive Windows console limitation documented in prior archived task records, unrelated to this change; the same test failed identically on a second full-suite run.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: final exit 0; 52 passed, 0 failed. The first full run had 3 failures only in newly added assertions that assumed raw newlines instead of the stub's JSON-escaped body text; after correcting the assertions the full target was run again with no production-code change.
- `git diff --check`: exit 0; all edited files normalized to CRLF.
- Not run: Linux/macOS builds and tests (standing Windows-only rule; Ether VM plus CI). The `se3_embedded` console-handler case is not treated as a new regression.

## Left over

- No known functional leftovers. The pre-existing untracked file `C：tempusage.txt` was not created or modified by this task and remains untouched. The commit is local on `feat/parallel-execution`; push was not requested. Deviation note: the baseline contained no dedicated binary or invalid-UTF-8 `--file` rejection tests, so two tests were added to pin the preserved messages and exit codes.

## Original prompt


Pi prompt — decouple gev --file from rrg
Baseline: feat/parallel-execution at 92c0e0b. Work on that branch.
Reasoning: high. One commit. Flowork task record as usual.
Goal
gev --file <path> "…" no longer uses rrg. The file is asked about as
plain text — exactly today's behaviour when rrg is not found, now
unconditional and without the stderr notes. The editor's rrg outline
(tui crate) is untouched; this is the CLI --file path only.
Current shape (cli/src/document.rs)
build_file_document snapshots the file bytes; for a source extension
it locates an rrg binary beside the exe or on PATH, runs
rrg --json -d 32 on a snapshot temp file, verifies the reported
hash/total_lines against the snapshot, and builds a structural
document (outline tree) — degrading to a plain document with a stderr
note on each failure class. The tree feeds the folded view and the
Full-policy outline text; cli/src/daemon.rs also renders
outline_text from it.
What to remove
rrg discovery (locate_rrg*, rrg_file_name), the subprocess
  invocation (both platform variants), outline JSON parsing
  (RrgSection, RrgOutline, parse_rrg_*, RrgOutcome),
  structural_doc, the snapshot temp file, and the FNV-1a hash
  mirror (its only consumer was the contract check).
The tree field and everything that renders from it:
  render_outline_text, section-title logic, the covered-line
  folding in view_text, and outline_text in the daemon assembly.
  view_text becomes the header plus every line numbered — what it
  already produces for a plain document.
All rrg stderr notes. A --file ask is now silent about structure,
  like a piped document.
What stays exactly as is
Snapshot semantics: one read at invocation, binary/NUL and
  invalid-UTF-8 rejection with the same messages and exit codes,
  normalize_lines, language = file extension or text.
Context policies View/Folded/Full and their message assembly —
  they simply always see the plain document now (Full sends an empty
  outline plus the source, as it does today without rrg).
The path-like guard and KNOWN_EXTENSIONS (the guard uses the
  list; it is no longer an outline-support list — update its comment).
Piped-document behaviour, help text, daemon route behaviour beyond
  the outline removal.
Docs that describe current --file behaviour (e.g.
  docs/ENGINEERING.md, docs/TECHNICAL.md if they state the rrg
  contract as current) updated to plain-text; archived checkpoint
  docs stay as history. Do not touch docs/A9-PLAN.md.
Tests
Delete tests for removed machinery (rrg discovery, outline parsing,
  hash mirror, snapshot temp, structural view/outline rendering).
Keep/adjust plain-document tests: --file on a source file sends
  the plain document with no rrg note even when an rrg binary is
  present beside the exe or on PATH (prove the decoupling — a fake
  rrg that would fail or emit garbage must not affect the ask).
Binary/invalid-UTF-8 rejection and piped-document tests unchanged
  and green.
Verification scope (standing rule)
Run tests Windows-natively only, each suite once — no WSL/Linux runs.
Linux verification is Ether's VM + CI. Enumerate every test target of
each package you touch (the cli crate has cli_ask, cli_command,
cli_delegate, cli_model, cli_recovery, cli_setup, se3_embedded,
cli_pipes, plus the bin suite — do not run a named subset). If a test
cannot run on Windows or a failure looks Linux-specific, report it as
not run and move on.
Report: commit SHA, files changed, lines removed, test results per
target, and any deviation from this prompt with its reason.
