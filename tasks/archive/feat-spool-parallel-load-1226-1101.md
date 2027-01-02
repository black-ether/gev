Agent: Pi
Start time: 2026-12-26 11:08:28 +0800 CST
End time: 2026-12-26 11:20:35 +0800 CST

- Outcome: Made the overflow spool safe for concurrent shell batches: file I/O runs outside the session spool mutex, session quota counts actual reserved/written bytes race-free, file slots are reserved atomically before create, writer settlement is non-blocking on the Session poll path, and limit results keep commands running with explicit partial/omitted statuses.

## Requirements checklist

- [x] Move artifact file create/remove out of the session spool mutex without sharding the lock.
- [x] Count actual bytes written with race-free quota accounting; do not restore full 8 MiB reservations or partition quota.
- [x] Keep 64 MiB and 32-file session limits effective under concurrent writes.
- [x] Keep 1 s writer-settle deadline but check settlement without blocking Session poll.
- [x] At either session limit commands still run and result states output was not fully saved; never silently fall back to excerpt alone.
- [x] Tests: concurrent artifacts do not starve each other on reservation; concurrent writers cannot exceed 64 MiB or 32 files; poll carries no blocking settle wait; limit results state output was not fully saved.
- [x] Run gev-ai lib + se1_shell + se1_embedded_log + cli_pipes and report per-suite counts and exit codes.

## What changed

- `ai/src/exec/spool.rs`: replaced full-artifact quota reservations with per-write actual-byte accounting (`charged_bytes`) reserved/reconciled under the spool mutex, retained through settlement or refunded on discard/omission/reset.
- Moved spool directory creation/file creation and all file/directory removal outside the session spool mutex. Added a separate directory-creation lock, atomic pre-create file-slot reservation (`reserved_files`), and a `RuntimeDir::create_file_in` helper; failed or cancelled creates release the slot and remove the file after unlock.
- Reworked writer settlement to distinguish per-artifact cap exhaustion, session quota truncation, and zero-byte quota omission; concurrent writers share the unpartitioned session quota without over-allocating.
- Added non-blocking `SpillHandle::poll_settle` with a shared 1 s settlement deadline and deadline-expiry cancellation; blocking `settle` remains for off-poll callers (custody joiner), and the Session poll path checks settlement without waiting.
- Added `SpillState` deadline fields and moved `execution_end`/result finalization to wait for writer settlement or deadline non-blockingly while preserving completion ordering.
- Added NT6 Part 2 integration tests covering actual-byte non-starvation with 10 delayed concurrent writers, concurrent 32-file enforcement plus a post-limit command, concurrent session-quota cap/exact persisted bytes/partial and omitted statuses, and non-blocking poll timing during a delayed writer deadline.
- `ai/src/temp.rs`: exposed `RuntimeDir::path` and `create_file_in` for off-lock file creation.

## How

- File count: under the spool mutex, a writer reserves one file slot only after checking `retained.len() + reserved_files < session_files`, then creates the file outside the lock; settlement atomically decrements the slot and either inserts retained metadata or removes the file outside the lock. This bounds physical files to the session limit even during concurrent creates.
- Quota: before each slice write, the writer atomically reserves `min(slice_len, session_bytes - charged_bytes)` under the spool mutex, truncates the slice and refunds any unused reservation after writing/errors, and leaves actual persisted bytes charged until settle/discard/reset refunds them. No writer can observe capacity another writer has already claimed.
- Settlement: the first poll check starts the absolute writer deadline; subsequent polls inspect state without waiting, returning `None` until writer completion or deadline expiry. Expiry marks the spool cancelled/deadline-expired so the poll-side finalizer can record `omitted_write_deadline` and cancel the writer; the blocking settle path reuses the same deadline/expired state.
- Limits: commands still execute normally; artifacts truncated by session quota or omitted by quota/file limits are reported through existing `PartialQuota`/`OmittedQuotaExhausted`/`OmittedFileLimit` statuses in the artifact notice and recording, never as an unmarked excerpt.

## Verification

Final required suites (run after the implementation and new tests):

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; top-level 680 passed, 0 failed, 0 ignored; helper subprocess invocations each reported 1 passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: exit 0; 81 passed, 0 failed, 0 ignored; helper child reported 1 passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 51 passed, 0 failed, 0 ignored.

Focused verification:

- `cargo test --manifest-path ai/Cargo.toml --test se1_shell nt6_part2`: 4 passed, 0 failed (actual-byte non-starvation, 32-file concurrent cap, session quota cap, non-blocking poll deadline).
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell nt1_step4`: 11 passed, 0 failed (existing spool range/limit/fault/lifecycle tests).
- `cargo check --manifest-path ai/Cargo.toml --tests`: exit 0.

## Left over

- Not pushed or merged (authorization not requested).
- Full CI dispatch not run; only local required suites and focused checks were run.

## Original prompt


NT6 Part 2 — Spool under parallel load: implementation prompt for Pi
Base: feat/parallel-execution at 1001ab6

Fix the overflow spool for parallel load (NT6 Part 2) in gev. Batches now execute concurrently (Part 1); the spool still assumes one writer at a time. The approach is decided — implement exactly this:
Artifact file create/remove currently happens under the session spool mutex, serialising the set; move the file work out of the mutex (do not shard the lock).
Each artifact reserves its full 8 MiB cap against the session quota from first write until settle, so reservation alone can starve late siblings; count actual bytes written instead (do not partition the quota into per-execution shares). The counting must be race-free: use atomic quota accounting or short-lived reservations for individual writes, so two concurrent writers cannot both observe the same available capacity and both consume it. Do not restore full 8 MiB upfront reservations, and do not hold the spool mutex during filesystem operations. The 64 MiB and 32-file limits must remain effective under concurrent writes.
The 1 s writer-settle deadline stays, but whether a writer has settled must be checked without blocking the Session poll path.
The 64 MiB and 32-file session limits still apply — do not raise them. When either is reached, commands still run, and the result states that output was not fully saved; never fall back to the excerpt alone silently.
Tests (exit criteria for this part):
Concurrent artifacts do not starve each other on reservation (actual bytes counted).
Concurrent writers cannot push the session past the 64 MiB or 32-file limit.
The poll path carries no blocking settle wait.
At either session limit (64 MiB, 32 files) commands still run and the result states that output was not fully saved.
Follow Flowork: one task record for the change in tasks/current/, moved to tasks/archive/ when done. Run the affected suites locally (gev-ai lib + se1_shell + se1_embedded_log + cli_pipes) and report per-suite counts with the runner's own exit codes.
