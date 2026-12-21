# SE2-D1 — Mechanical Test Separation

- Agent: Pi
- Started: 2026-12-21T14:58:00+08:00
- Completed: PENDING

## Report

- Outcome: PENDING
- What changed: PENDING
- How: PENDING
- Verification: PENDING
- Left over: PENDING

## Revisions

- Accepted production implementation: `9e7f063`
- Accepted and CI-verified production/test content: `2d9e360`
- SE2 documentation closeout: `40e6737`
- D1 branch-point revision: `d41ea63`
- D1 implementation: PENDING
- D1 branch: `refactor/se2-d1-test-separation`

## Baseline and plan amendments

- Verified local HEAD and `origin/shell-execution` both `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`; working tree clean. `git diff --stat 2d9e360..d41ea63` touches only `AGENTS.md`, `MAP.md` and archived/closeout task records (documentation-only).
- Created `refactor/se2-d1-test-separation` from `d41ea63`.
- Updated external `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md` in place for the five approved amendments: branch point `d41ea63` vs accepted code `2d9e360`; equivalence normalization allowance; single-file `exec/tests.rs` and `exec/unix/tests.rs`; verification dedup and local `warmed_mixed_resource_stability` skip; final CI dispatch by pushed branch + headSha verification and both full CI/release packaging required for combined D1–D3 acceptance with no intermediate packaging.

## Checkpoint D1.1 — Windows test-only extraction

- Files added: `ai/src/exec/windows/test_seams.rs`, `ai/src/exec/windows/test_fixture_support.rs`, `ai/src/exec/windows/tests/{mod,support,ownership,prelaunch,supervision,emergency}.rs`, `ai/src/exec/windows/transport/tests.rs`.
- Modified: `ai/src/exec/windows.rs` (inline modules replaced by `#[cfg(test)]` declarations), `ai/src/exec/windows/transport.rs` (`#[cfg(test)] mod tests;`).
- Existing `windows/tests/{joint,registered,stability,transport}.rs` and `windows/reader/tests.rs` unchanged at exact paths.
- Test path changes: 63 moved inline Windows tests gain `ownership`/`prelaunch`/`supervision`/`emergency` grouping module; `panic_cleanup_helper_body` and `restrictive_parent_helper_body` remain `exec::windows::tests::<name>`. `exec::windows::transport::tests::*` unchanged. Self-spawn strings (`exec::windows::tests::panic_cleanup_helper_body`, `exec::windows::tests::restrictive_parent_helper_body`, `exec::windows::reader::tests::native_foreign_first_client`) unchanged.
- Non-move changes: module declarations (`test_seams`, `test_fixture_support`, `tests` converted inline -> file; new child `mod` declarations in `tests/mod.rs`); `use super::*;` headers in new support/group files; shared test helpers made `pub(super)`/`pub(in crate::exec::windows)` for cross-test-module access; `TestProcess::handle` and inherent methods visibility; two necessary module-relative paths normalized (`super::super::CustodyPhase`/`super::super::custody::test_seams` -> `crate::exec::...`); `tests/mod.rs` re-exports the four reader-used fixture helpers. Production bodies untouched.
- Verification: Windows `cargo check --manifest-path ai/Cargo.toml --all-targets` passed; targeted Windows ownership (20), prelaunch (9), transport inline (11), reader foreign-client, direct helper-body execution with `GEV_SE2B1B_PANIC_CLEANUP=1`/`GEV_SE2B1B_RESTRICTIVE_PARENT_JOB=1` and parent self-spawn tests passed; before/after lib inventory both 569 tests.

## Checkpoint D1.2 — Custody, Unix and exec-root test-only extraction

- Files added: `ai/src/exec/custody/tests/{mod,support,lifecycle,panics,deposits}.rs`, `ai/src/exec/unix/tests.rs`, `ai/src/exec/tests.rs`.
- Modified: `ai/src/exec/custody.rs`, `ai/src/exec/unix.rs`, `ai/src/exec/mod.rs` (inline `mod tests` replaced by `#[cfg(test)] mod tests;`; production function bodies untouched).
- Test paths: `exec::custody::tests::<name>` -> `exec::custody::tests::{lifecycle,panics,deposits}::<name>` for 36 tests (function names preserved, `exec::custody::tests::` prefix preserved); `exec::unix::tests::*` and `exec::tests::*` unchanged (single-file extraction preserves exact module paths).
- Non-move changes: module declarations and test child modules; `use super::*;` headers in new test files; moved test-support items and inherent methods made `pub(super)` for sibling test access (test-only visibility; no production items widened); `quarantine_lease_ids`/`terminal_retained_len` moved with other shared custody test support; `FakeLease` kept its existing `pub(super)` spelling (effective visibility narrowed to test support only, unused by production).
- Verification: Windows `cargo check --path ai/Cargo.toml --all-targets` and targeted Windows `exec::custody::tests::` (36 passed), `exec::tests::` (11 passed) passed; Unix all-target check at D1.1 passed; Windows lib inventory remained 569 tests.

## Requirements checklist

- [ ] Verify clean baseline at `d41ea63`, docs-only since `2d9e360`, branch from `d41ea63`.
- [ ] Read updated workflow instructions, `MAP.md` and external SE2 decomposition plan.
- [ ] Apply approved plan amendments in place (branch point, equivalence normalization, simplified D1, verification dedup/stability skip, final CI branch/headSha + packaging acceptance).
- [ ] Implement D1.1: Windows test seams, fixture support, inline test groups, transport tests extraction.
- [ ] Implement D1.2: custody grouped tests, Unix single tests file, exec-root single tests file.
- [ ] Preserve production function bodies, unconditional seams, public paths, cfg gates, fixtures/synchronization, helper source, assertions, coverage, exact self-spawn names and reader fixture imports.
- [ ] No visibility widening beyond approved test/module wiring; no D2/D3/dependencies/unrelated fixes.
- [ ] Record before/after test inventories and exact path mappings.
- [ ] Mechanical equivalence evidence and explicit non-move accounting per checkpoint.
- [ ] Targeted native Windows + ext4 WSL tests at checkpoints; broader D1 suites/all-target checks on both platforms; verify self-spawn helper execution.
- [ ] `git diff --check`; archive task; commit and push unmerged; no CI dispatch/polling/D2.

## Original prompt

```text
# SE2-D1 — Mechanical Test Separation

## Baseline
Repository: `C:\Users\ncode\scripts\gev`

Branch: `shell-execution`

- Accepted production implementation: `9e7f063`
- Accepted and CI-verified production/test content: `2d9e360`
- SE2 documentation closeout: `40e6737`
- D1 branch-point revision: `d41ea63`

Verify that local HEAD and origin/shell-execution both resolve to `d41ea63`, the working tree is clean, and all changes since `2d9e360` are documentation-only.

Read the updated repository workflow instructions before implementation.

If any baseline condition fails, stop and report.

Create the D1 feature branch from `d41ea63`.

Read:

- `MAP.md`
- `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`

## Part A — Apply approved plan amendments

1. Distinguish the accepted code revision from the actual decomposition branch point. Branch from the latest consolidated documentation baseline, not directly from `2d9e360`.

2. Mechanical equivalence may normalize indentation and whitespace outside literals, necessary module-relative paths, explicitly accounted test-name strings and approved visibility changes. Preserve all other content, including raw strings, helper executable source, assertions and synchronization.

3. Simplify D1:
   - Exec-root inline tests move to `exec/tests.rs`.
   - Unix inline tests move to `exec/unix/tests.rs`.
   - Preserve their existing module paths and test names.
   - Retain the proposed Windows and custody test groupings where justified by responsibility and fixture cohesion.

4. Remove redundant verification runs. Broad Windows test filters already include reader and transport tests. Exclude `warmed_mixed_resource_stability` from repeated local broad verification, while preserving the test and normal final CI coverage.

5. Final CI dispatch uses the pushed branch name and verifies the resulting headSha. Final combined D1–D3 acceptance requires both full test CI and release packaging. No packaging runs at intermediate checkpoints.

Update the external plan in place. These amendments are approved; no further planning round is required.

## Part B — Implement D1 only

Create branch:

`refactor/se2-d1-test-separation`

Implement D1.1 and D1.2 according to the amended plan.

Move inline tests, Windows test seams and test fixtures into dedicated files.

Keep production function bodies unchanged.

Keep unconditional Unix and custody test seams in their existing locations.

Preserve existing public paths, cfg gates, fixture synchronization, helper executable source, test assertions and coverage.

Preserve exact self-spawn test names and reader fixture import paths.

Do not widen production visibility to accommodate test extraction.

No D2, D3, deferred production decomposition, new abstractions, dependency changes or unrelated corrections.

## Verification

Record before/after test inventories and exact path mappings.

Provide mechanical equivalence evidence and explicit non-move accounting for each checkpoint.

Use targeted native Windows and native ext4 WSL tests at intermediate checkpoints.

At the D1 boundary, run broader affected suites and all-target checks on both platforms.

Verify self-spawn helper execution, not merely parent-test success.

Avoid redundant test filters and historical stability campaigns.

Do not modify or suppress failing tests. Investigate unexpected failures against the accepted baseline.

Run `git diff --check`.

## Deliverable

Archive the task with:

- Exact branch-point and implementation revisions.
- Moved-file inventory.
- Before/after source sizes.
- Mechanical equivalence evidence.
- Every non-move change.
- Test inventory and results.
- Remaining limitations.

Commit and push the D1 branch unmerged.

Do not dispatch remote CI, poll workflows or start D2.

Stop for review.
```
