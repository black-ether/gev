Agent: Pi
Start time: 2026-12-26 15:58:23 +0800
End time: 2026-12-26 16:08:13 +0800

- Outcome: Implemented per-batch worktree file-change collection in the gev session layer, with snapshot-delta data exposed as a new `Outcome::FileChanges` and a matching `file_changes` session-log event.

## Requirements checklist

- [x] Track worktree changes per native shell batch in the gev session layer, with snapshot capture at first execution admission and after the batch drains.
- [x] Snapshot tracked changes via `git diff --numstat HEAD` plus `git status --porcelain`; snapshot untracked existence and direct line counts, marking NUL-first-chunk files binary without line counts.
- [x] Derive per-file created/modified/deleted deltas with added/removed lines and binary flag; split renames into deletion plus creation; pre-existing dirt contributes only its batch delta.
- [x] Discover repository root with `git rev-parse --show-toplevel`; disable tracking silently outside a worktree or on git absence/failure, never failing or altering execution.
- [x] Emit a new session outcome with batch correlation id and file changes once per changed batch after drain; forward through daemon automatically.
- [x] Record a `file_changes` session-log event with the same payload when recording is on; emit nothing for unchanged batches.
- [x] Add tests for create/modify/delete, parallel combined delta, pre-dirtied file delta, binary file, non-repository cwd, and unchanged worktree, skipping gracefully without git.
- [x] Run only gev-ai lib, se1_shell, se1_embedded_log, and cli_pipes once each on native Windows; report per-suite counts and exit codes.
- [x] Commit on `feat/parallel-execution`, archive task record, leave tree clean, do not push.

## What changed

- Added `ai/src/session/file_tracking.rs`: git-root discovery, tracked numstat/status snapshot collection, direct untracked line/binary inspection, and snapshot-delta classification. Git failures or a non-repository working directory return no snapshot silently; renames are collected with `--no-renames` as deletion plus creation.
- Added public `FileChange` and `FileChangeClassification` (with `FileChangeKind` alias) plain-data types and `Outcome::FileChanges { batch_id, turn_id, request_id, files }` in `ai/src/session.rs`.
- Added Session batch identity and working-directory selection, and wired snapshot capture before the first admitted execution of a batch and delta emission after the batch's history result commit in `ai/src/session/native.rs` / `observation.rs`.
- Recorded matching `file_changes` events through the existing native activity logger path, with schema keys added to the embedded logger encoder.
- Updated exhaustive outcome consumers in the editor and existing session outcome tag test.
- Added six worktree-tracking tests to `ai/tests/se1_shell.rs`, including log-event payload verification.

## How

- Each native batch carries a pending/active/off snapshot state. The first Ready admission captures the repository snapshot before calling `start_execution`; a failed admission resets a captured snapshot to pending. A batch with no admitted executions or tracking off emits nothing.
- After all batch results are committed to history, the session captures the repository again, computes per-path deltas against the start snapshot, and emits one `Outcome::FileChanges` plus one `file_changes` log event only when at least one file changed. Cancellation paths do not claim a drained batch.
- Delta accounting compares cumulative tracked numstat counts so pre-existing dirt contributes only the batch's line changes, uses status transitions for created/modified/deleted classification, counts untracked files directly by lines (or marks NUL-first-chunk files binary with zero line counts), and treats renames as deletion plus creation through git's no-renames output.

## Verification

Windows native only (no WSL/Linux commands run; each required suite run once):

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 687 passed, 0 failed, 0 ignored (helper subprocess runs reported 1 passed each).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 90 passed, 0 failed, 0 ignored (including the six new file-tracking tests; helper child reported 1 passed).
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 54 passed, 0 failed, 0 ignored.

## Left over

- No CLI rendering of file changes was added (Part 3); the TUI ignores the new outcome.
- Not pushed or merged (push not requested).
- Scratch verification logs removed; task-owned changes are limited to the commit.

## Original prompt


File tracking, v3 Part 1 (collection)
Base: HEAD of feat/parallel-execution. 

Track worktree file changes caused by shell executions, per batch, in the gev session layer (so embedded and daemon sessions behave the same). This part is collection, recording, and a new session outcome — no CLI rendering yet (Part 3).
Mechanism — snapshot deltas around each batch:
When a batch's first execution is admitted, capture the worktree state of the repository containing the session's working directory; when the batch has fully drained (all results committed), capture it again. The difference is the batch's file changes. Attribution is per batch, never per command — siblings run concurrently and cannot be separated.
A snapshot is: for tracked files, git diff --numstat HEAD plus git status --porcelain classifications; for untracked files, their existence and line count (count lines directly; a file whose content looks binary — NUL byte in its first chunk — is counted as a file with no line counts). Deltas between the two snapshots give, per file: created, modified, or deleted, with added/removed line counts. Because the delta is between the two snapshots, changes that predate the batch (an already-dirty file) contribute only what the batch itself changed.
Discovery: git rev-parse --show-toplevel from the working directory. Outside a worktree, or if git is missing or any git invocation fails, tracking is off for that batch — silently. File tracking must never fail, delay beyond its two snapshot points, or alter an execution.
Renames reported by git count as a deletion plus a creation.
Outputs of this part:
A new session outcome carrying the batch's changes as plain data (execution/batch correlation id, and per file: path relative to the repository root, classification, added lines, removed lines, binary flag), emitted once per batch that changed at least one file, after the batch drains. Follow the execution-started outcome's precedent so daemon forwarding comes free.
A file_changes event with the same payload in the session log, when recording is on.
Nothing is emitted for a batch that changed no files.
Tests (skip gracefully if git is unavailable on the machine): in a temp git repository — a batch that creates, modifies, and deletes files yields exactly those classifications and line counts; a parallel batch's changes arrive as one combined delta; a pre-dirtied file contributes only the batch's own delta; a binary file is counted without line counts; a non-repository working directory produces no outcome and no error; an unchanged worktree produces no outcome.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Commit on feat/parallel-execution; leave the tree clean; do not push unless asked.
Verification scope — firm rule, no exceptions. Run tests on Windows natively only. Do not run any test, build, or verification under WSL or any Linux environment — Linux verification is handled separately (Ether's VM and CI) and is not part of your work, however relevant it looks. Run only these, once each: gev-ai lib, se1_shell, se1_embedded_log, cli_pipes. Report per-suite counts with the runner's own exit codes. If a named test cannot run on Windows, or a failure looks Linux-specific, report it as not run and move on — do not switch environments to cover it.
