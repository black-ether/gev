# SE2-D3 — Windows Transport Decomposition

- Agent: Pi
- Started: 2026-12-21T15:49:27+08:00
- Completed: 2026-12-21T15:58:14+08:00

## Report

- Outcome: done. D3.1 is implemented on `refactor/se2-d3-windows-transport` (unmerged). Branch point and D2 archive tip `9e65ecd989b417790eb873563c387296755c86b7`; D3.1 implementation commit `5cadd378dd30fcf381336facb86b0bf2f69132c8`; this task archive is the closing commit.
- What changed:
  - Split `ai/src/exec/windows/transport.rs` into `transport/resolution.rs`, `transport/encoding.rs` and `transport/executor.rs`, keeping `transport.rs` as the module root/re-export surface and leaving `transport/tests.rs` byte-identical.
  - Added a separate reproducible D3 equivalence script `tasks/archive/verify-se2-d3-equivalence.py`; the D2 script `tasks/archive/verify-se2-d2-equivalence.py` remains unchanged and independently passes.
  - No behavior, public API, dependency, binding, abstraction, cfg gate or test changes; D1/D2 production and test files were not modified.
- How: mechanical per-item extraction preserving item text byte-for-byte after removing only added `pub(super) ` tokens. Non-move changes are limited to the three module declarations, root/child module wiring imports, root public/crate re-exports preserving every existing path, one `#[allow(unused_imports)]` on the root crate-visible re-export group, 19 `pub(super)` visibility tokens within the private transport module tree, and blank-line separators. `ProgressMailbox` ownership, `Drop`, lock scope, single-slot replacement and progress publication remain together in `executor.rs`; Git Bash/PowerShell verification remains with resolution; environment/command encoding and spec preparation remain in encoding.
- Verification: baseline ancestry/clean-tree checks passed; targeted Windows transport tests 11 passed; D3 boundary native Windows all-target check passed; broad native Windows `exec::windows::` 149 passed (`warmed_mixed_resource_stability` skipped locally), custody 36, `se1_shell` 46, `se2b3_windows` 4; Windows library inventory 569 names and 150 `exec::windows::` names exactly match D2; native ext4 WSL all-target check passed with shared-code tests exec 11, custody 36, Unix 22; equivalence PASS (54/54 items, 19 `pub(super)` tokens, public/crate surface and `transport/tests.rs` unchanged; D2 PASS 93/93); `git diff --check` passed.
- Left over: `warmed_mixed_resource_stability` was intentionally excluded from repeated local broad verification per approved policy and preserved unchanged for normal final CI; no remote CI, release packaging or workflow polling was performed; branch is unmerged; `MAP.md` was not modified; no deferred decomposition or host integration started. Combined D1–D3 independent evaluation, full CI and release packaging remain later gates. No failures.

## Revisions

- Accepted SE2 production/test content: `2d9e3606c8ced66a2d82c1dc83d023017401a84c`
- Consolidated decomposition baseline: `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`
- D1 implementation: `a1fcdd46a8592c9b8f60136d3895773262c382b3`
- D1 archive and branch tip: `9589cac566ebee38e1ee0e318d34b7520a285535`
- D2.1 implementation commit: `092e9101dba47d1e0824ece107a1f7e823b249c9`
- D2 implementation revision: `02f04e35d5caed1efadf87ded6e4eba517f44753`
- D2 archive tip / D3 branch point: `9e65ecd989b417790eb873563c387296755c86b7`
- D3.1 implementation commit: `5cadd378dd30fcf381336facb86b0bf2f69132c8`
- D3 branch: `refactor/se2-d3-windows-transport`
- D3 closing archive commit: this task archive commit

## Baseline and context

- Fetched `origin/refactor/se2-d2-windows-native`; it resolved to `9e65ecd989b417790eb873563c387296755c86b7`.
- Verified expected ancestry: `2d9e360`, `d41ea63`, `9589cac` and D2 implementation `02f04e35d5caed1efadf87ded6e4eba517f44753` are ancestors of the tip. `git log --stat 02f04e3..9e65ecd` changes only the D2 task record moving from `tasks/current/` to `tasks/archive/` (documentation-only archive change).
- Working tree was clean before branch creation; created `refactor/se2-d3-windows-transport` from `9e65ecd`. D1/D2 were not merged into `shell-execution`.
- Read `AGENTS.md`, `MAP.md`, the cross-cutting rules and D3 section of `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`, the D2 task archive and `tasks/archive/verify-se2-d2-equivalence.py`.

## Module ownership boundaries

- `ai/src/exec/windows/transport.rs` (module root) — original module docs unchanged; private module declarations `mod resolution; mod encoding; mod executor;`; root `pub`/`pub(crate)` re-exports preserving every existing path and visibility; `#[cfg(test)] mod tests;`; root `#[allow(unused_imports)]` on the crate-visible re-export group; test-facing `#[cfg(test)]` imports preserving names consumed through `use super::*` in the unchanged `transport/tests.rs`. No production behavior.
- `ai/src/exec/windows/transport/resolution.rs` — shell selection and executable discovery: `ShellSelection`, `file_name_lower`, `path_component_eq`, `is_wsl_launcher_path`, `is_pe_executable`, `git_root_layout_valid`, `verified_git_bash_launcher`, `env_value`, `split_windows_path`, `path_has_name`, `find_git_bash`, `verified_pwsh`, `find_pwsh`, `powershell_5_1_refusal`, `explicit_sh_refusal`, `wsl_refusal`, `unsupported_explicit`, `is_powershell_5_1_name`, `resolve_git_bash_explicit_path`, `resolve_pwsh_explicit_path`, `resolve_windows_shell`. Preserves native Git Bash launcher verification, PowerShell 7 version-resource verification, WSL launcher exclusions and explicit/automatic selection/refusal policy.
- `ai/src/exec/windows/transport/encoding.rs` — prepared environment and transport representation: `GIT_BASH_COMMAND_ENV`, `GIT_BASH_RUNNER`, `WINDOWS_COMMAND_LINE_MAX_UTF16`, `WINDOWS_ENV_BLOCK_MAX_UTF16`, `wide`, `is_well_formed_utf16`, `PreparedShellEnv`, `prepare_shell_and_env`, `validate_prepared_env`, `build_windows_environment_block`, `sanitize_transport_env`, `push_windows_quoted_arg`, `build_windows_command_line`, `base64_encode`, `powershell_encoded_command`, `git_bash_invocation_args`, `powershell_invocation_args`, `validate_common`, `recheck_pinned_executable`, `spec_from_prepared`. Preserves private command variable removal/injection, credential-filtered prepared environment handling, exact limits, UTF-16LE Base64 and freshness/refusal semantics.
- `ai/src/exec/windows/transport/executor.rs` — concrete executor and progress mailbox: `SNAPSHOT_MIN_INTERVAL` (100 ms), `SNAPSHOT_MIN_NEW_BYTES` (4096), `Mailboxes`, `ProgressMailbox` with its impl and `Drop`, `WindowsShellExecutor` with inherent impl, `Default` and `ShellExecutor` impls, `run_prepared`, and `#[cfg(test)] execute_prepared`. Mailbox ownership, Drop guard, lock scope, single-slot replacement, publication and unwind cleanup remain together.
- `ai/src/exec/windows/transport/tests.rs` — unchanged (SHA-256 `c592020a6e326c5617337c07d1e7136795bd54eaa114196c78ae585612bbbb10`); all 11 transport tests keep their exact names/path.

## Before/after source sizes

| File | Before | After |
|---|---:|---:|
| `ai/src/exec/windows/transport.rs` | 1086 | 80 |
| `ai/src/exec/windows/transport/resolution.rs` | 0 | 444 |
| `ai/src/exec/windows/transport/encoding.rs` | 0 | 408 |
| `ai/src/exec/windows/transport/executor.rs` | 0 | 211 |
| `ai/src/exec/windows/transport/tests.rs` | 364 | 364 |
| **Production total** | **1086** | **1143** |
| **Whole transport directory** | **1450** | **1507** |

## Mechanical equivalence evidence

Method (reproducible separate script `tasks/archive/verify-se2-d3-equivalence.py`, default baseline revision `9e65ecd989b417790eb873563c387296755c86b7`; D2 remains independently verifiable with unchanged `tasks/archive/verify-se2-d2-equivalence.py`):

- Parses the baseline `transport.rs` (`9e65ecd:ai/src/exec/windows/transport.rs`, identical transport content to D2 implementation `02f04e3`) and the final `transport.rs` root plus `transport/{resolution,encoding,executor}.rs` as top-level items including leading attributes, doc comments and safety comments.
- Requires the root module header (module docs) to be byte-identical; baseline header SHA-256 `b28ffbdc54988fc2a9d02da53b58c73c425a927ba0184c34848c8d612ebab14e`; baseline full file SHA-256 `512d4d0a0c208991ea92acb237be7609342477a0e1d03c3c9a7d2632a562b674`.
- Compares every baseline non-import top-level item to exactly one destination item after normalizing only added `pub(super) ` visibility tokens. No qualified-path changes were needed. Bodies, literals, attributes, constants, cfg gates, doc/safety comments, field/declaration order, synchronization, Drop/lock/catch structure and the 100 ms/4096 thresholds are byte-identical.
- Accounts for destination top-level `use` imports, root `pub`/`pub(crate)` re-exports and new private module declarations separately; rejects any other unmatched destination or baseline item.
- Verifies the effective public re-export set matches the baseline public surface (`PreparedShellEnv`, `SNAPSHOT_MIN_INTERVAL`, `SNAPSHOT_MIN_NEW_BYTES`, `ShellSelection`, `WINDOWS_COMMAND_LINE_MAX_UTF16`, `WINDOWS_ENV_BLOCK_MAX_UTF16`, `WindowsShellExecutor`, `prepare_shell_and_env`, `resolve_windows_shell`) plus unchanged `ResourceState`/`ResourceStatus` re-export, and the crate-visible set matches the baseline (`GIT_BASH_COMMAND_ENV`, `GIT_BASH_RUNNER`, `build_windows_environment_block`, `execute_prepared`, `spec_from_prepared`, `validate_prepared_env`). New child modules are private.
- Verifies `ai/src/exec/windows/transport/tests.rs` is byte-identical to baseline.
- Command: `python tasks/archive/verify-se2-d3-equivalence.py`. Result: **PASS**; 54/54 baseline non-import items matched, 19 `pub(super)` tokens added, 0 qualified-path adjustments, public/crate re-export surfaces preserved. `python tasks/archive/verify-se2-d2-equivalence.py` still **PASS** (93/93 baseline D2 items, 108 `pub(super)` tokens, 2 path adjustments).

Per-destination canonical digests (SHA-256 of concatenated normalized per-item SHA-256 digests):

| Destination | Items | Aggregate digest |
|---|---:|---|
| `ai/src/exec/windows/transport.rs` | 1 | `231c11d8dcfc5f7ef3732c98f558f0c55b70d7cb1f1b77ca725329a1e8fb44ae` |
| `ai/src/exec/windows/transport/resolution.rs` | 21 | `131c3bfa6f18ce9b9e2110036bc5e057fcce58b18ea71d54dd2d7cdf943b2ba3` |
| `ai/src/exec/windows/transport/encoding.rs` | 20 | `f693d45fd69ac3d9d81d0daf795505f0292594c486903695cd31f108a5a1e020` |
| `ai/src/exec/windows/transport/executor.rs` | 12 | `b3717511e53674317d7c0b6bfc485a10c3f35956564ebed411a8ad6074f1a382` |

## Visibility adjustments (complete; all `pub(super)` within private transport submodules)

No baseline `pub` or `pub(crate)` declaration was widened, narrowed or moved outside the transport module. Baseline `transport.rs` had no `pub(super)`. All 19 added tokens restore access needed after moving private items into sibling submodules (parent transport root/test module or sibling owner):

- `resolution.rs` (7): `file_name_lower`, `is_wsl_launcher_path`, `verified_git_bash_launcher`, `env_value`, `verified_pwsh`, `find_pwsh`, `powershell_5_1_refusal`.
- `encoding.rs` (6): `wide`, `sanitize_transport_env`, `build_windows_command_line`, `base64_encode`, `powershell_encoded_command`, `git_bash_invocation_args`.
- `executor.rs` (6): `Mailboxes` type alias; `ProgressMailbox` struct; `ProgressMailbox.last_at` field; `ProgressMailbox::open`; `ProgressMailbox::publish`; `WindowsShellExecutor.mailboxes` field. No broader ownership exposure: `ProgressMailbox` other fields and `WindowsShellExecutor.registry` remain private.

## Non-move changes (complete accounting)

- **Module declarations:** added private `mod resolution;`, `mod encoding;`, `mod executor;` in `transport.rs`. Preserved `#[cfg(test)] mod tests;` at the root (exact existing `exec::windows::transport::tests` path). `windows.rs` (`pub mod transport;`), `exec/mod.rs` (`pub use windows::transport as windows_shell;`, `pub use windows_shell::WindowsShellExecutor;`) and all D1/D2 module wiring were untouched.
- **Root imports/re-exports (`transport.rs`, all wiring):**
  - `pub use super::super::custody::{ResourceState, ResourceStatus};` (unchanged)
  - `pub use resolution::{resolve_windows_shell, ShellSelection};`
  - `pub use encoding::{prepare_shell_and_env, PreparedShellEnv, WINDOWS_COMMAND_LINE_MAX_UTF16, WINDOWS_ENV_BLOCK_MAX_UTF16};`
  - `pub use executor::{WindowsShellExecutor, SNAPSHOT_MIN_INTERVAL, SNAPSHOT_MIN_NEW_BYTES};`
  - `#[allow(unused_imports)] pub(crate) use encoding::{build_windows_environment_block, spec_from_prepared, validate_prepared_env, GIT_BASH_COMMAND_ENV, GIT_BASH_RUNNER};` (attribute added only to avoid a new unused-import warning while preserving crate-visible paths not consumed outside the transport tests)
  - `#[cfg(test)] pub(crate) use executor::execute_prepared;`
  - `#[cfg(test)] use encoding::{base64_encode, build_windows_command_line, git_bash_invocation_args, powershell_encoded_command, sanitize_transport_env};`
  - `#[cfg(test)] use executor::ProgressMailbox;`
  - `#[cfg(test)] use resolution::{env_value, find_pwsh};`
  - `#[cfg(test)] use std::ffi::{OsStr, OsString};`, `#[cfg(test)] use std::os::windows::ffi::OsStringExt;`, `#[cfg(test)] use std::path::{Path, PathBuf};`, `#[cfg(test)] use std::time::Instant;` and `#[cfg(test)] use super::super::{collector::BoundedCollector, DispatchId, ExecDialect, PreparedExecRequest, ResolvedShell, ShellExecutor, MAX_SHELL_TIMEOUT_S};` — preserve names consumed by unchanged `transport/tests.rs` through `use super::*`.
- **Child module imports:**
  - `resolution.rs`: `std::ffi::{OsStr, OsString}`; `std::io::Read`; `std::os::windows::ffi::{OsStrExt, OsStringExt}`; `std::path::{Path, PathBuf}`; `super::super::super::{env_names_equal, ExecDialect, ResolvedShell}`; `super::encoding::wide`.
  - `encoding.rs`: `std::ffi::{OsStr, OsString}`; `std::os::windows::ffi::OsStrExt`; `std::path::Path`; `super::super::super::{build_child_environment, env_names_equal, ExecDialect, PreparedExecRequest, ResolvedShell, MAX_SHELL_TIMEOUT_S}`; `super::super::WindowsProcessSpec`; `super::resolution::{file_name_lower, is_wsl_launcher_path, powershell_5_1_refusal, resolve_windows_shell, verified_git_bash_launcher, verified_pwsh, ShellSelection}`.
  - `executor.rs`: `std::collections::HashMap`; `std::sync::{Arc, Mutex}`; `std::time::{Duration, Instant}`; `super::super::super::custody::ResourceStatus`; `super::super::super::{collector::BoundedCollector, CleanupStatus, CustodyId, CustodyReport, DispatchId, ExecControl, ExecOutcome, ExecResult, ExecutionSink, OutputExcerpt, OutputSnapshot, PreparedExecRequest, ShellExecutor, ShutdownOutcome}`; `super::super::{execute_with_output, WindowsOwnershipRegistry}`; `super::encoding::spec_from_prepared`.
- **Attributes/cfg:** existing `#[cfg(test)]` on `execute_prepared` and the `tests` module preserved; the `#[cfg(test)]` gates on root test-only imports are new wiring only; one `#[allow(unused_imports)]` added on the root crate-visible re-export group. No cfg gates changed on moved items or `WindowsProcessSpec.stdio`.
- **Qualified-path adjustments:** none (0) inside moved bodies.
- **Ordering/placement:** items grouped by responsibility; `ProgressMailbox`, its impl and `Drop` and `WindowsShellExecutor` stay together with `run_prepared`/`execute_prepared`; Git Bash/PowerShell verification stays in `resolution.rs`; environment/encoding/spec preparation stays in `encoding.rs`; no field declaration order, initialization order, Drop behavior, lock scope, catch boundary, call order, constant, literal, error string or synchronization operation changed.
- **Whitespace:** top-level blank-line separators between imports and relocated item groups only; no changes inside item bodies, literals, comments or indentation.
- **Tests/test names/self-spawn paths:** no changes; `transport/tests.rs` byte-identical (SHA-256 above), no `#[test]` added in production modules.
- **No** behavior, public API, dependency, new binding, new abstraction/accessor/lock helper, or D3 deferred/host-integration changes.

## Verification results

- **Baseline/process:** `git fetch origin refactor/se2-d2-windows-native`; tip `9e65ecd`; `02f04e3` ancestor; post-implementation changes documentation-only; working tree clean; branch created from `9e65ecd`.
- **Targeted native Windows during extraction:** `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::transport::tests:: -- --skip warmed_mixed_resource_stability`: 11 passed, 0 failed, 558 filtered.
- **Native Windows D3 boundary:**
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed (only pre-existing `windows.rs` unused test imports `Path`/`PathBuf`/`std::ptr` and pre-existing `se1_shell` unused-`Result` warnings; no new warnings in moved transport code).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::windows:: -- --skip warmed_mixed_resource_stability`: 149 passed, 0 failed, 420 filtered (includes all 11 transport unit tests and external `tests::transport` integration tests).
  - `cargo test --manifest-path ai/Cargo.toml --lib custody::tests::`: 36 passed, 0 failed, 533 filtered.
  - `cargo test --manifest-path ai/Cargo.toml --test se1_shell --test se2b3_windows`: 46 passed, 4 passed, 0 failed.
  - Inventory: `cargo test --manifest-path ai/Cargo.toml --lib -- --list` -> 569 test names, 150 `exec::windows::`, 11 `exec::windows::transport::`; exact sorted-name diff against D2 baseline `9e65ecd` worktree is empty (569/569 identical).
- **Native ext4 WSL:** new detached worktree `/home/blacketherjojo/src/gev-d3` at `5cadd37` sharing persistent target `/home/blacketherjojo/src/gev/target` via `CARGO_TARGET_DIR`; `cargo check --manifest-path ai/Cargo.toml --all-targets` passed (existing warnings only); `cargo test --lib exec::tests::` 11 passed, `--lib exec::custody::tests::` 36 passed, `--lib exec::unix::tests::` 22 passed, 0 failures; counts match D2. Persistent `/home/blacketherjojo/src/gev` checkout's unrelated uncommitted `ai/src/exec/custody.rs` and `ai/src/exec/unix.rs` changes and existing worktrees were left untouched.
- **Equivalence/diff:** D3 script PASS (54/54 items, 19 `pub(super)` tokens, 0 path adjustments, public/crate surfaces and tests unchanged); D2 script independent PASS (93/93 items); `git diff --check` passed; `git diff --name-status 9e65ecd..5cadd37` touches only `transport.rs`, the three new `transport/*.rs` files, the D3 script and task record.
- **Scope/process:** no remote CI dispatch, release packaging, workflow polling, branch merge or D3 deferred work; `MAP.md` not updated; branch unmerged pending combined D1–D3 independent evaluation. No failures.

## Requirements checklist

- [x] Fetch/resolve `origin/refactor/se2-d2-windows-native`; verify D2 implementation ancestry and documentation-only archive tail; record branch point `9e65ecd`; clean tree; create D3 branch from verified tip; do not merge D1/D2 into shell-execution.
- [x] Read workflow instructions, `MAP.md`, cross-cutting rules and D3 section of the decomposition plan, D2 task archive and D2 equivalence script.
- [x] Implement D3.1 only: split `transport.rs` into `transport/{resolution,encoding,executor}.rs`; keep `transport.rs` as module root and preserve `transport/tests.rs`; keep mailbox ownership/Drop/lock/publication together; avoid unnecessary ownership exposure.
- [x] Mechanical extraction only; preserve all public/crate-visible paths, `exec::windows_shell`, `exec::WindowsShellExecutor`, `ResourceState`/`ResourceStatus` re-exports, shell selection/fallback, Git Bash/PowerShell verification, private env/credential filtering, limits, freshness/refusals, 100 ms/4096 thresholds, mailbox replacement/terminal delivery/unwind cleanup, test names/fixtures/cfg/assertions; no new deps/bindings/abstractions/APIs/behavior; D1/D2 files untouched except allowed transport wiring; no deferred/host work.
- [x] Reproducible separate D3 equivalence script preserving independent D2 verification; compare every moved item; account all non-move changes and visibility adjustments; verify effective visibility and public re-export paths unchanged.
- [x] Targeted native Windows transport tests during extraction; D3 boundary Windows all-target, broad affected execution tests excluding `warmed_mixed_resource_stability` locally, custody, SE1/SE2b.3, WSL all-target and affected shared-code tests, inventory/name parity against D2, equivalence, `git diff --check`; avoid redundant filters/historical stability campaigns; do not disturb unrelated WSL changes.
- [x] Archive task with exact revisions, boundaries, sizes, reproducible equivalence evidence, complete non-move accounting, visibility adjustments and verification; commit and push D3 branch unmerged; no remote CI/packaging/polling/merge; `MAP.md` unchanged; stop for combined D1–D3 independent evaluation.

## Original prompt

```text
# SE2-D3 — Windows Transport Decomposition

Use a fresh session.

## Baseline

Repository: `C:\Users\ncode\scripts\gev`

- Accepted SE2 production/test content: `2d9e360`
- Consolidated decomposition baseline: `d41ea63`
- D1 archive: `9589cac566ebee38e1ee0e318d34b7520a285535`
- D2 implementation: `02f04e35d5caed1efadf87ded6e4eba517f44753`
- D2 review: ACCEPT

Fetch and resolve `origin/refactor/se2-d2-windows-native`.

Verify that its tip contains the D2 implementation and that subsequent changes are documentation-only archive changes.

Record the exact branch-point SHA. Require a clean working tree and normal Git write access.

Create `refactor/se2-d3-windows-transport` from the verified D2 archive tip.

Do not merge D1 or D2 into shell-execution.

## Required context

Read:

- Current repository workflow instructions.
- MAP.md.
- The cross-cutting rules and D3 section of `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`.
- D2 task archive and `tasks/archive/verify-se2-d2-equivalence.py`.

## Scope

Implement D3.1 only.

Split `ai/src/exec/windows/transport.rs` into:

- `transport/resolution.rs`: shell selection, executable discovery, Git Bash and PowerShell verification.
- `transport/encoding.rs`: prepared environment, command-line encoding, environment-block construction, transport validation and specification preparation.
- `transport/executor.rs`: concrete WindowsShellExecutor, progress mailbox, execution dispatch and associated guards.

Keep transport.rs as the module root and preserve the existing transport/tests.rs.

Keep mailbox ownership, Drop guard, lock scope and progress publication together.

Do not force a proposed boundary if doing so requires unnecessary ownership exposure.

## Hard constraints

Mechanical extraction only.

Preserve:

- Every existing public and crate-visible path.
- `exec::windows_shell` and `exec::WindowsShellExecutor`.
- ResourceState and ResourceStatus re-exports.
- Existing shell selection and fallback policy.
- Native Git Bash launcher verification.
- Private command environment handling and credential filtering.
- PowerShell 7 verification and UTF-16LE encoding.
- Exact command-line and environment-block limits.
- Freshness checks and refusal semantics.
- Progress thresholds of 100 ms and 4096 bytes.
- Single-slot mailbox replacement, terminal delivery and unwind cleanup.
- All test names, fixtures, cfg gates and assertions.

No new dependencies, bindings, abstractions, public APIs or behavior changes.

Do not modify D1/D2 production or test files except unavoidable and explicitly accounted module wiring.

Do not implement deferred decomposition or host integration.

## Mechanical equivalence

Reuse the D2 reproducible comparison approach.

Provide a separate D3 verification script or extend the existing procedure without losing the ability to verify D2 independently.

Compare every moved item, preserving literals, attributes, constants, safety comments, synchronization and Drop boundaries.

Account for every non-move change and every visibility adjustment.

Verify that effective visibility and public re-export paths remain unchanged.

## Verification

Run targeted native Windows transport tests during extraction.

At the D3 boundary:

- Native Windows AI all-target compilation.
- Broad affected Windows execution tests, excluding warmed_mixed_resource_stability locally.
- Shared custody tests.
- SE1 and SE2b.3 integration targets.
- Native ext4 WSL all-target compilation.
- Affected shared-code tests.
- Test inventory and name parity against D2.
- Mechanical-equivalence verification.
- git diff --check.

Avoid redundant test filters and repeated historical resource-stability campaigns.

Do not disturb unrelated WSL worktree changes.

## Deliverable

Archive the task with exact revisions, module boundaries, before/after source sizes, reproducible equivalence evidence, complete non-move accounting, visibility adjustments and verification results.

Commit and push the D3 feature branch unmerged.

Do not dispatch remote CI, release packaging, poll workflows or merge branches.

Do not update MAP.md prematurely.

Stop for combined D1–D3 independent evaluation.
```
