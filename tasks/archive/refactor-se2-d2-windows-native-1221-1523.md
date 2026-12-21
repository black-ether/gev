# SE2-D2 — Windows Native Production Decomposition

- Agent: Pi
- Started: 2026-12-21T15:22:59+08:00
- Completed: 2026-12-21T15:43:00+08:00

## Report

- Outcome: done. D2.1 and D2.2 are implemented on `refactor/se2-d2-windows-native` (unmerged). Branch point `9589cac566ebee38e1ee0e318d34b7520a285535`; D2.1 implementation commit `092e9101dba47d1e0824ece107a1f7e823b249c9`; D2.2 implementation revision `02f04e35d5caed1efadf87ded6e4eba517f44753`; this task archive is the closing commit.
- What changed:
  - Extracted Windows native production code into `ai/src/exec/windows/{handle,lease,registry,acquisition,native,spec,supervision}.rs` with the ownership boundaries listed below.
  - Reduced `ai/src/exec/windows.rs` to the module header/inner attribute, module declarations (`mod combined; mod reader; pub mod transport;` plus the seven D2 modules and test seam/test module declarations), module wiring imports/re-exports and the two genuinely shared timeout constants (`SUPERVISOR_POLL_SLICE`, `TERMINATION_SETTLEMENT_BOUND`).
  - No changes to `transport.rs`, `reader.rs` or `combined.rs` (including logic, imports and comments); no changes to `custody.rs`, `unix.rs`, `exec/mod.rs`, test sources/fixtures, public API, dependencies or cfg gates; no D3 or deferred decomposition work.
- How: mechanical extraction of whole top-level items; only approved wiring imports/module declarations, `pub(super)` visibility additions within the Windows module tree, two qualified-path adjustments, and top-level blank-line separators were changed. Reproducible equivalence script `tasks/archive/verify-se2-d2-equivalence.py` matches all 93 baseline non-import items byte-for-byte after that approved normalization.
- Verification: baseline ancestry/clean-tree checks passed; Windows all-target check passed; targeted D2.1/D2.2 tests passed; D2 boundary passed native Windows broad `exec::windows::` (149 passed, `warmed_mixed_resource_stability` skipped locally), custody 36, `se1_shell` 46, `se2b3_windows` 4; Windows library inventory 569 test names unchanged from D1; native ext4 WSL all-target check and affected shared-code tests passed (exec 11, custody 36, Unix 22); `git diff --check` passed.
- Left over: `warmed_mixed_resource_stability` was intentionally excluded from local verification per approved amendment and preserved unchanged for normal final CI; no remote CI was dispatched or polled; branch is unmerged; D3/deferred work not started. WSL verification used a new native ext4 worktree `/home/blacketherjojo/src/gev-d2` at `02f04e3` sharing `/home/blacketherjojo/src/gev/target`; the persistent `/home/blacketherjojo/src/gev` checkout's unrelated uncommitted changes (`ai/src/exec/custody.rs`, `ai/src/exec/unix.rs` on `feat/se2b0-custody-extraction`) and other existing worktrees were left untouched. No failures.

## Revisions

- Accepted SE2 production/test content: `2d9e3606c8ced66a2d82c1dc83d023017401a84c`
- Consolidated decomposition baseline: `d41ea634a55ea8cd4e02ecb3f35e898d128918ec`
- D1 implementation: `a1fcdd46a8592c9b8f60136d3895773262c382b3`
- D1 archive and branch tip: `9589cac566ebee38e1ee0e318d34b7520a285535`
- D2 branch point: `9589cac566ebee38e1ee0e318d34b7520a285535`
- D2.1 implementation commit: `092e9101dba47d1e0824ece107a1f7e823b249c9`
- D2.2 implementation revision: `02f04e35d5caed1efadf87ded6e4eba517f44753`
- D2 branch: `refactor/se2-d2-windows-native`
- D2 closing archive commit: this task archive commit

## Baseline and context

- Fetched `origin/refactor/se2-d1-test-separation`; it resolves to `9589cac566ebee38e1ee0e318d34b7520a285535`.
- Verified expected ancestry: `2d9e360`, `d41ea63` and `a1fcdd46a8592c9b8f60136d3895773262c382b3` are all ancestors of `9589cac`; the `a1fcdd4..9589cac` tail only moves the D1 task record from `tasks/current/` to `tasks/archive/` (documentation-only archive tail).
- Working tree was clean before branch creation; created `refactor/se2-d2-windows-native` from `9589cac`. D1 was not merged into `shell-execution`.
- Read `AGENTS.md`, `MAP.md`, the current source facts/cross-cutting rules/D2 checkpoints of `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md` (deferred sections not loaded), and `tasks/archive/refactor-se2-d1-test-separation-1221-1458.md`.

## Module ownership boundaries

- `ai/src/exec/windows.rs` — module root wiring only: `#![allow(dead_code)]`, original module docs, `mod combined;`, `mod reader;`, `pub mod transport;`, `mod handle;`, `mod lease;`, `mod registry;`, `mod acquisition;`, `mod native;`, `mod spec;`, `mod supervision;`, `#[cfg(test)] pub(crate) mod test_seams;`, `#[cfg(test)] pub(crate) mod test_fixture_support;`, `#[cfg(test)] pub(crate) mod tests;`, module wiring imports/re-exports, and shared constants `SUPERVISOR_POLL_SLICE` / `TERMINATION_SETTLEMENT_BOUND`.
- `ai/src/exec/windows/handle.rs` — handle primitives and explicit disposal: `HandleFailureSentinel`, `HandleAcquireError`, `HandleCloseError`, `HandleCloseOutcome` (+ impl), `HandleCloseState`, `HandleIdentityProbe`, `close_handle_once`, `OwnedHandle` (+ `unsafe impl Send`, impl), `SettlementHandle` (+ impl), `close_optional_owned`, `close_optional_settlement`, `disposal_residual_message`.
- `ai/src/exec/windows/lease.rs` — lease, setup and backend cleanup ownership: `TerminalTransition`, `AssignmentState`, `ResumeState`, `ResumeThreadClass`, `classify_resume_thread`, `WindowsChildStdio` (+ impl), `unwind_panic_text`, `PrelaunchFailure`, `PrelaunchSetup` (+ impl, `Drop`), `prelaunch_cleanup_status`, `finish_prelaunch_run`, `install_private_job`, `configure_private_job`, `create_private_job`, `WindowsLease` (+ impl), `WindowsBackend` (+ `CustodyBackend` impl), `cleanup_windows_lease`, `inline_cleanup`, `inline_capture_cleanup`, `cleanup_and_finalize_windows_lease`, `cleanup_until`, `cleanup_status_from_attempt`.
- `ai/src/exec/windows/registry.rs` — `WindowsOwnershipRegistry` (+ impl with process-lifetime `CORE: OnceLock<CustodyRegistry<WindowsBackend>>` anchor, fixture/capacity constructors, resource/custody delegation, `#[cfg(test)] Drop` anchor behavior). `CustodyRegistry::anchored`/`capacity`/`take_fixture_lease` remain in `custody.rs` unchanged.
- `ai/src/exec/windows/acquisition.rs` — pre-creation ownership/acquisition/publication: `PreCreationOwnership` (+ impl), `AcquisitionState`, `AcquisitionFailure`, `ConfirmedFailureRollback`, `AcquisitionGuard` (+ impl, `Drop`), `ArmedProcessOutputSlot` (+ impl), `PublishedProcess` (+ main impl, `Drop`, and the relocated `emergency_cleanup_and_finalize` impl all kept together).
- `ai/src/exec/windows/native.rs` — existing direct Win32 wrappers and attribute-list helpers: `CLEANUP_EXIT_CODE`, `ProcThreadAttributeList` (+ impl, `Drop`), `query_job_active_processes`, `wait_process_handle`, `exit_code_of_process`, `terminate_process_handle`, `terminate_job_handle`, `process_is_in_job`, `handle_is_valid`, `probe_handle_identity`, `call_resume_thread`. Existing `windows_sys` calls, arguments, safety comments and error handling are verbatim; no new bindings.
- `ai/src/exec/windows/spec.rs` — `WindowsProcessSpec` (keeping the `#[cfg(test)]` `stdio` field gate), `WindowsProcessRun`, `validate_absolute_path`, `validate_command_line`, `validate_environment_block`, `pre_spawn_run`.
- `ai/src/exec/windows/supervision.rs` — `TerminalCause` (+ impl), `SupervisionOutcome`, `supervise_published_process`, `execute_process`, `execute_with_output`; supervision ordering, terminal precedence, panic `catch_unwind` boundaries and cleanup proof call order preserved verbatim.

## Before/after source sizes

| File | Before | After |
|---|---:|---:|
| `ai/src/exec/windows.rs` | 3528 | 140 |
| `ai/src/exec/windows/handle.rs` | 0 | 390 |
| `ai/src/exec/windows/lease.rs` | 0 | 1430 |
| `ai/src/exec/windows/registry.rs` | 0 | 128 |
| `ai/src/exec/windows/acquisition.rs` | 0 | 585 |
| `ai/src/exec/windows/native.rs` | 0 | 255 |
| `ai/src/exec/windows/spec.rs` | 0 | 113 |
| `ai/src/exec/windows/supervision.rs` | 0 | 628 |
| **Total** | **3528** | **3669** |

Unchanged production/test files include `windows/{combined,reader,transport,test_seams,test_fixture_support}.rs`, `windows/reader.rs`, `windows/reader/tests.rs`, `windows/transport.rs`, `windows/transport/tests.rs`, `windows/tests/*`, `exec/custody.rs`, `exec/unix.rs`, `exec/mod.rs` and integration tests.

## Mechanical equivalence evidence

Method (reproducible script `tasks/archive/verify-se2-d2-equivalence.py`, default baseline revision `9589cac`):

- Parses the baseline `9589cac:ai/src/exec/windows.rs` and the final `windows.rs` plus every existing D2 module file as top-level items (including leading attributes, doc comments and safety comments).
- Requires the `windows.rs` header (inner attribute + module docs) to be byte-identical (SHA-256 `74787bb3e83313e92614c423eb62a9cc2514e4618f1548220e666f9e6638a50c`); baseline full file SHA-256 `d16ac692b0f7758c5bc206a715c16cbf60691e8ccc01e36541d7d407c86310cf`.
- Compares every baseline non-import top-level item to exactly one destination item after normalizing only: added `pub(super) ` tokens and `crate::exec::custody` -> `super::custody` (asserted exactly 2 occurrences); literals, attributes, cfg gates, doc/safety comments, field/declaration order, bodies, synchronization and Drop/catch/lock structure are byte-for-byte identical.
- Accounts for destination top-level `use` imports and new module declarations separately; rejects any other unmatched destination or baseline item.
- Command: `python tasks/archive/verify-se2-d2-equivalence.py`. Result: **PASS**; 93/93 baseline non-import items matched, 108 `pub(super)` tokens added, 2 qualified-path adjustments. The same script passed at D2.1 commit `092e910` and final code `02f04e3`.

Per-destination canonical digests (SHA-256 of concatenated normalized per-item SHA-256 digests):

| Destination | Items | Aggregate digest |
|---|---:|---|
| `ai/src/exec/windows.rs` | 8 | `9dc72198027721278ff382041b12f36e31b31482dfe6d634dd929b0ab2a3def4` |
| `ai/src/exec/windows/handle.rs` | 16 | `6b09d952d6d167bad2db8b3ee4c86797a5787fd388c6a41fdabb005c5b174c5c` |
| `ai/src/exec/windows/lease.rs` | 27 | `941c8db480f9ed285bbffec421a0bd0133ef568941bb64ef59100510a4b08160` |
| `ai/src/exec/windows/registry.rs` | 3 | `5129695c62b40041b2d4abefceeedbea0ae3d44a1a03b0e5e856fdbfb48100cd` |
| `ai/src/exec/windows/acquisition.rs` | 14 | `eb2bd0843199de4f3f628f99b09c6005723ac0a08e02a4b07585a4d9290fe945` |
| `ai/src/exec/windows/native.rs` | 13 | `df85d4f1faabea8d18625533cf0ba97921f2e8f6d5c703909603f69fda685e27` |
| `ai/src/exec/windows/spec.rs` | 6 | `08c2a783ac0d2be35d263ccf9ca089d984aea0727fb1d66f5d04acb9e1e9c7f2` |
| `ai/src/exec/windows/supervision.rs` | 6 | `b4a9eac0b1643df6e5cc1ef0121e2849378c4955f71745069327d36aab93d92b` |

## Visibility adjustments (complete; all approved `pub(super)` within `windows`)

No existing `pub(crate)`/`pub` declaration was widened, narrowed or moved outside the Windows module; baseline `windows.rs` had no `pub(super)`. All added tokens restore effective visibility inside the `windows` module tree after moving private items into sibling modules: 108 total tokens:

- `handle.rs` (16): `is_residual`, `residual_code`; `HandleCloseState`, `HandleIdentityProbe` enums; `OwnedHandle.close_state`; `OwnedHandle::{from_successful_output, raw, try_close_in_place, forget_without_close}`; `SettlementHandle::{from_successful_output, from_owned_handle, raw, forget_without_close}`; `close_optional_owned`, `close_optional_settlement`, `disposal_residual_message`.
- `lease.rs` (63): `WindowsChildStdio` fields `stdin`/`stdout`/`reader` and methods `prepare_output`/`stdin_raw`/`stdout_raw`/`make_inheritable`/`close_explicitly`/`has_residual_handles`; `PrelaunchSetup` struct, fields `stdio`/`job` and methods `new`/`stdio`/`install_job`/`install_admission`/`prepare_stdio`/`take_armed_setup`/`take_admitted_armed_setup`; free functions `finish_prelaunch_run`, `install_private_job`, `create_private_job`; `WindowsLease` all 22 fields (`job`, `process`, `thread`, `child_stdin`, `child_stdout`, `reader`, `inline_cutoff`, `reap_cutoff`, `assignment`, `assignment_error`, `resume`, `leader_exit_known`, `leader_exit_code`, `process_proved`, `process_settled`, `ownership_lost`, `job_lost`, `process_lost`, `setup_cleanup_failed`, `disposal_identity_lost`, `last_error`, `historical_error`) and methods `empty`/`with_setup`/`publish_successful_creation`/`has_residual_ownership`/`has_reader_resources`/`job_raw`/`process_raw`/`thread_raw`/`child_stdin_raw`/`child_stdout_raw`/`close_child_handles_explicitly`/`close_thread_handle_explicitly`/`mark_process_lost`/`dispose_no_process_setup`/`dispose_settled_handles`/`observe`; free functions `cleanup_status_from_attempt`, `inline_cleanup`, `inline_capture_cleanup`.
- `registry.rs` (3): `WindowsOwnershipRegistry.registry` field; `fixture`, `with_capacity`.
- `acquisition.rs` (8): `PreCreationOwnership` fields `reservation`/`deposit`/`lease`; `PublishedProcess` fields `lease`/`deposit`/`reservation`; `PublishedProcess::deposit_residual_ownership`, `PublishedProcess::emergency_cleanup_and_finalize` (second impl).
- `native.rs` (12): `ProcThreadAttributeList` struct + methods `new`/`raw`/`delete`; `query_job_active_processes`, `wait_process_handle`, `exit_code_of_process`, `terminate_process_handle`, `terminate_job_handle`, `process_is_in_job`, `probe_handle_identity`, `call_resume_thread` (`handle_is_valid` stayed private).
- `spec.rs` (5): `WindowsProcessSpec.stdio` (`#[cfg(test)]` kept) and `validate_absolute_path`/`validate_command_line`/`validate_environment_block`/`pre_spawn_run` (`configure_private_job` and `TerminalCause::into_outcome` stayed private).
- `supervision.rs` (1): `TerminalCause` enum (variants retain enum visibility).

## Non-move changes (complete accounting)

- **Module declarations:** added seven private module declarations in `windows.rs`: `mod handle; mod lease; mod registry; mod acquisition; mod native; mod spec; mod supervision;`. Preserved exact existing declarations/paths: `mod combined; mod reader; pub mod transport;`, `#[cfg(test)] pub(crate) mod test_seams;`, `#[cfg(test)] pub(crate) mod test_fixture_support;`, `#[cfg(test)] pub(crate) mod tests;`. `test_seams`/`test_fixture_support` declarations and their docs were repositioned near the top of `windows.rs` (content/cfg unchanged).
- **Re-export wiring inside `windows`:** root private wiring globs `use handle::*; use lease::*; use native::*; use registry::*; use spec::*; use supervision::*;` and `#[cfg(test)] use acquisition::*;`; all `use` declarations (new/moved/gated) are listed verbatim below. Root imports that were only needed by tests/descendants are gated `#[cfg(test)]` (`combined` exports, `Path`/`PathBuf`, `ptr`, test-used Win32 names and exec/custody names); imports now owned by the new modules were removed from root; original root `OsStrExt`/path/ptr/Win32 imports were redistributed to owning modules. No `pub use` changed anywhere.
- **Qualified-path adjustments (2, in `registry.rs` moved bodies only):** `Self::with_capacity(super::custody::CUSTODY_REGISTRY_CAPACITY)` -> `Self::with_capacity(crate::exec::custody::CUSTODY_REGISTRY_CAPACITY)`; `pub(crate) fn resources(&self) -> Vec<super::custody::ResourceStatus>` -> `Vec<crate::exec::custody::ResourceStatus>`. No other path changes inside moved bodies.
- **Cfg placement:** existing `#[cfg(test)]` gates preserved on `WindowsProcessSpec.stdio`, `create_private_job`, `test_seams`/`test_fixture_support`/`tests`, `WindowsLease` fixture helpers and all hooks; added `#[cfg(test)]` on imports for test-only names/modules as listed above.
- **Ordering/placement:** items grouped into responsibility modules; `PublishedProcess::emergency_cleanup_and_finalize` impl moved next to `PublishedProcess` main impl + `Drop`; `install_private_job`/`configure_private_job`/`create_private_job` placed with `PrelaunchSetup` in `lease.rs`; `CLEANUP_EXIT_CODE` placed in `native.rs`; `TerminalCause` placed in `supervision.rs`; `cleanup_status_from_attempt` in `lease.rs`. No field declaration order, struct initialization order, Drop associated behavior, lock scope, `catch_unwind` boundary, call order or synchronization operation changed.
- **Whitespace:** only top-level blank-line separators between relocated item groups / moved files and import grouping (no changes inside item bodies, literals, comments or indentation).
- **Test paths/names/self-spawn strings:** no changes (all test sources byte-identical to D1; no `#[test]` in new production modules).
- **No** behavior, public API, dependency, new binding, new abstraction/accessor/lock helper, transport/reader/combined logic, or D3/deferred changes.

Final import/re-export wiring inventory (non-move):

```rust
// ai/src/exec/windows.rs
use super::{collector::BoundedCollector, OutputLimits};
#[cfg(test)]
use combined::{supervise_running_leader, Capture};
use reader::ReaderLease;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_HANDLE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
#[cfg(test)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
#[cfg(test)]
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
#[cfg(test)]
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
    STARTUPINFOW,
};
use super::custody::{BackendAttempt, BackendDisposition, CustodyDeposit, CustodyReservation};
#[cfg(test)]
use super::custody::{BackendObservedState, CustodyBackend};
use super::{ExecControl, OutputExcerpt};
#[cfg(test)]
use super::{
    CleanupStatus, CustodyId, CustodyReport, DispatchId, ExecOutcome, ExecResult, ExecutionId,
    ShutdownOutcome,
};
#[cfg(test)]
use acquisition::*;
use handle::*;
use lease::*;
use native::*;
use registry::*;
use spec::*;
use supervision::*;

// ai/src/exec/windows/handle.rs
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
#[cfg(test)]
use super::{test_seams, tests};
use super::probe_handle_identity;

// ai/src/exec/windows/lease.rs
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_HANDLE, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use super::super::custody::{
    BackendAttempt, BackendDisposition, BackendObservation, BackendObservedState, CustodyBackend,
    CustodyReservation,
};
use super::super::{
    CleanupFailure, CleanupStatus, CustodyId, CustodyPhase, ExecOutcome, ExecutionId,
};
use super::acquisition::PreCreationOwnership;
use super::combined::{self, Capture};
use super::handle::{
    close_optional_owned, close_optional_settlement, disposal_residual_message, HandleCloseError,
    HandleCloseOutcome, HandleIdentityProbe, OwnedHandle, SettlementHandle,
};
use super::reader::{self, ReaderLease};
use super::{
    exit_code_of_process, pre_spawn_run, process_is_in_job, probe_handle_identity,
    query_job_active_processes, terminate_job_handle, terminate_process_handle,
    wait_process_handle, WindowsProcessRun, SUPERVISOR_POLL_SLICE, TERMINATION_SETTLEMENT_BOUND,
};
#[cfg(test)]
use super::{test_seams, tests};

// ai/src/exec/windows/registry.rs
use std::time::Duration;
use super::super::custody::CustodyRegistry;
use super::super::{
    CustodyId, CustodyReport, DispatchId, ExecControl, ExecutionId, ShutdownOutcome,
};
use super::acquisition::PreCreationOwnership;
use super::lease::{WindowsBackend, WindowsLease};

// ai/src/exec/windows/acquisition.rs
use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;
use super::super::custody::{BackendAttempt, BackendDisposition, CustodyDeposit, CustodyReservation};
use super::super::CustodyId;
use super::handle::OwnedHandle;
use super::lease::{
    inline_cleanup, AssignmentState, ResumeState, WindowsBackend, WindowsChildStdio, WindowsLease,
};
#[cfg(test)]
use super::{test_seams, tests};

// ai/src/exec/windows/native.rs
use std::ptr;
use windows_sys::Win32::Foundation::{
    GetHandleInformation, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_HANDLE, HANDLE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectBasicAccountingInformation, QueryInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows_sys::Win32::System::Threading::{
    DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList,
    ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
};
use super::handle::HandleIdentityProbe;
#[cfg(test)]
use super::{test_seams, tests};

// ai/src/exec/windows/spec.rs
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use super::super::{CleanupStatus, ExecOutcome, ExecResult, ExecutionId, OutputExcerpt};
use super::lease::{AssignmentState, ResumeState};
#[cfg(test)]
use super::lease::WindowsChildStdio;

// ai/src/exec/windows/supervision.rs
use std::ptr;
use std::time::Instant;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};
use super::super::custody::{BackendAttempt, BackendDisposition};
use super::super::{
    collector::BoundedCollector, CleanupFailure, CleanupStatus, DispatchId, ExecControl,
    ExecOutcome, ExecResult, OutputExcerpt, OutputLimits,
};
use super::acquisition::PublishedProcess;
use super::combined::{self, supervise_running_leader, Capture};
use super::handle::{close_optional_owned, disposal_residual_message};
#[cfg(test)]
use super::handle::HandleCloseState;
use super::lease::{
    cleanup_status_from_attempt, classify_resume_thread, finish_prelaunch_run,
    inline_capture_cleanup, install_private_job, AssignmentState, PrelaunchSetup, ResumeState,
    ResumeThreadClass,
};
use super::native::{call_resume_thread, ProcThreadAttributeList};
use super::registry::WindowsOwnershipRegistry;
use super::spec::{
    pre_spawn_run, validate_absolute_path, validate_command_line, validate_environment_block,
    WindowsProcessRun, WindowsProcessSpec,
};
#[cfg(test)]
use super::{test_seams, tests};
```

## Checkpoints

- **D2.1** (`092e9101dba47d1e0824ece107a1f7e823b249c9`): extracted `handle.rs`, `lease.rs`, `registry.rs`, `acquisition.rs`; `windows.rs` retained remaining production items. Targeted verification: Windows `cargo check --manifest-path ai/Cargo.toml --all-targets` passed; `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests:: -- --skip warmed_mixed_resource_stability` passed (main harness 109 passed, 0 failed, 460 filtered, plus 1+1 self-spawn helper passes); equivalence script PASS (93 items, 88 `pub(super)` at that checkpoint); `git diff --check` passed.
- **D2.2** (`02f04e35d5caed1efadf87ded6e4eba517f44753`): extracted `native.rs`, `spec.rs`, `supervision.rs`; moved job setup helpers to `lease.rs`; reduced `windows.rs` to 140 lines. Targeted verification: all-target check passed with no `gev-ai` warnings; `exec::windows::tests::supervision::` 22 passed; `exec::windows::tests::prelaunch::` 9 passed (+1 helper); equivalence script PASS (93 items, 108 `pub(super)`); `git diff --check` passed.

## Verification results

- **Windows native:**
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed (existing `se1_shell` unused-`Result` warnings only; no warnings in moved Windows code).
  - D2.1 targeted `cargo test --manifest-path ai/Cargo.toml --lib exec::windows::tests:: -- --skip warmed_mixed_resource_stability`: 109 passed, 0 failed, 460 filtered (569 total inventory); self-spawn helper invocations passed.
  - D2.2 targeted: `exec::windows::tests::supervision::` 22 passed, 547 filtered; `exec::windows::tests::prelaunch::` 9 passed (+1 helper), 0 failed.
  - D2 boundary broad `cargo test --manifest-path ai/Cargo.toml --lib exec::windows:: -- --skip warmed_mixed_resource_stability`: 149 passed, 0 failed, 420 filtered (same counts as D1 boundary; includes joint/registered/stability/reader/transport; helper self-spawn tests passed).
  - D2 boundary `cargo test --manifest-path ai/Cargo.toml --lib custody::tests::`: 36 passed, 0 failed, 533 filtered.
  - D2 boundary `cargo test --manifest-path ai/Cargo.toml --test se1_shell --test se2b3_windows`: 46 passed and 4 passed, 0 failed.
  - Inventory: `cargo test --manifest-path ai/Cargo.toml --lib -- --list` = 569 test names (D1 = 569), including 150 `exec::windows::` tests (149 broad + locally skipped `warmed_mixed_resource_stability`); `git diff --quiet 9589cac 02f04e3 -- ai/tests ai/src/exec/windows/tests ai/src/exec/windows/reader ai/src/exec/windows/test_seams.rs ai/src/exec/windows/test_fixture_support.rs ai/src/exec/windows/transport.rs ai/src/exec/windows/transport ai/src/exec/windows/combined.rs ai/src/exec/windows/reader.rs ai/src/exec/custody.rs ai/src/exec/unix.rs ai/src/exec/mod.rs` passed (test sources identical to D1); no `#[test]` added in production files.
- **Native ext4 WSL (worktree `/home/blacketherjojo/src/gev-d2` at `02f04e3`, sharing persistent target `/home/blacketherjojo/src/gev/target` via `CARGO_TARGET_DIR`):**
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed (existing custody test-support dead-code and `se1_shell` unused-`Result` warnings only).
  - `cargo test --manifest-path ai/Cargo.toml --lib exec::tests::`: 11 passed; `--lib exec::custody::tests::`: 36 passed; `--lib exec::unix::tests::`: 22 passed; 0 failures; counts match D1.
- **Equivalence/diff:** `python tasks/archive/verify-se2-d2-equivalence.py` PASS (93/93 baseline items; 108 approved `pub(super)`; 2 path adjustments); `git diff --check` passed on all changes.
- **Scope/process:** no remote CI dispatch/polling, no merge, no D3/deferred work; D1 branch not merged into `shell-execution`.

## Requirements checklist

- [x] Verify `origin/refactor/se2-d1-test-separation` = `9589cac`, expected ancestry, documentation-only archive tail, clean tree; create branch from `9589cac`; do not merge D1 into `shell-execution`.
- [x] Read workflow instructions, `MAP.md`, plan current facts/rules/D2 checkpoints and D1 archive.
- [x] Implement D2.1: extract `handle.rs`, `lease.rs`, `registry.rs`, `acquisition.rs`; keep Drop/cleanup together, registry anchor, and all `PublishedProcess` impls together.
- [x] Implement D2.2: extract `native.rs`, `spec.rs`, `supervision.rs`; preserve Win32 calls, safety comments, supervision ordering/precedence/panic boundaries/cleanup proofs; reduce `windows.rs`.
- [x] Mechanical extraction only; no behavior/API/dependency changes; preserve cfg gates/test hooks/field/init order/Drop/locks/catch boundaries/constants/error strings/synchronization/test names/fixtures/self-spawn paths; no changes to `transport.rs`, `reader.rs`, `combined.rs`; no D3/deferred.
- [x] Use minimum internal visibility (`pub(super)` only, within Windows module); all non-move changes and visibility adjustments accounted; reproducible equivalence script preserved.
- [x] Targeted native Windows tests after D2.1 and D2.2; D2 boundary Windows all-target, broad Windows tests (excluding warmed locally), custody, SE1/SE2b.3, WSL all-target + affected shared-code tests, inventory/name parity, equivalence/non-move evidence, `git diff --check`.
- [x] Archive task with revisions/boundaries/sizes/evidence/non-move/visibility/verification/limitations; commit and push D2 branch unmerged; no remote CI/polling/merge/D3.

## Original prompt

```text
# SE2-D2 — Windows Native Production Decomposition

Use a fresh session.

## Baseline

Repository: `C:\Users\ncode\scripts\gev`

- Accepted SE2 production/test content: `2d9e360`
- Consolidated decomposition baseline: `d41ea63`
- D1 implementation: `a1fcdd46a8592c9b8f60136d3895773262c382b3`
- D1 archive and branch tip: `9589cac`
- D1 review: ACCEPT

Fetch and verify that `origin/refactor/se2-d1-test-separation` resolves to `9589cac`, with the expected ancestry and documentation-only archive tail.

Require a clean working tree and normal Git write access. Stop if these conditions fail.

Create branch `refactor/se2-d2-windows-native` from `9589cac`.

Do not merge D1 into shell-execution.

## Required context

Read:

- Current repository workflow instructions.
- `MAP.md`.
- `C:\Users\ncode\scripts\gev-docs\context\SE2-DECOMPOSITION-PLAN.md`: current source facts, cross-cutting rules and D2 checkpoints.
- `tasks/archive/refactor-se2-d1-test-separation-1221-1458.md`: equivalence method, non-move accounting and relevant verification evidence.

Do not load the deferred decomposition sections unless required to resolve an explicit boundary question.

## Scope

Implement D2.1 and D2.2 only.

### D2.1 — Ownership, acquisition and lease

Extract the proposed responsibilities into:

- `windows/handle.rs`
- `windows/lease.rs`
- `windows/registry.rs`
- `windows/acquisition.rs`

Keep ownership-sensitive types, their Drop implementations and associated cleanup transitions together.

Preserve the process-lifetime registry anchor.

Keep PublishedProcess and all its implementations, including emergency cleanup, together.

### D2.2 — Native wrappers, specification and supervision

Extract the proposed responsibilities into:

- `windows/native.rs`
- `windows/spec.rs`
- `windows/supervision.rs`

Move existing Win32 wrappers without changing their implementation or introducing new bindings.

Preserve supervision ordering, terminal precedence, panic boundaries and cleanup proofs.

Reduce windows.rs to appropriate module wiring and genuinely shared items.

## Hard constraints

- Mechanical extraction only.
- No production behavior changes.
- No new abstraction, accessor layer, locking helper or dependency.
- No public API changes.
- Preserve all existing cfg gates and test hooks.
- Preserve field declaration order, initialization order, Drop behavior, lock scopes and catch_unwind boundaries.
- Preserve all native call arguments, safety comments, constants, error strings and synchronization operations.
- Preserve D1 test names, fixtures and self-spawn paths.
- Do not change transport.rs, reader.rs or combined.rs logic.
- Do not implement D3 or deferred production decomposition.

Use the minimum internal visibility required for module wiring.

If a proposed split requires broad exposure of mutable ownership fields or visibility beyond the owning Windows module, stop at that boundary and report. Do not force the planned file tree at the expense of encapsulation.

## Mechanical equivalence

Reuse D1's literal-preserving per-item comparison method.

Compare every moved function, type, impl, attribute, constant, static, safety comment and synchronization operation against the D1 baseline.

Normalize only explicitly approved module wiring, qualified-path adjustments, visibility and whitespace outside literals.

Account for every non-move change.

Preserve the comparison procedure or script in a reproducible form for Hana's final independent evaluation.

## Verification

Use targeted native Windows tests after D2.1 and D2.2.

At the D2 boundary:

- Native Windows AI all-target compilation.
- Broad affected Windows library tests, excluding warmed_mixed_resource_stability locally.
- Shared custody tests.
- SE1 and SE2b.3 integration targets.
- Native ext4 WSL all-target compilation and affected shared-code tests.
- Test inventory and name parity against D1.
- Mechanical-equivalence and non-move evidence.
- git diff --check.

Do not repeat narrower filters after successful broader verification unless investigating a failure.

Do not repeat historical resource-stability campaigns.

Do not disturb unrelated changes in existing WSL checkouts.

## Deliverable

Archive the task with exact revisions, module ownership boundaries, before/after source sizes, reproducible equivalence evidence, all non-move changes, visibility adjustments, verification results and remaining limitations.

Commit and push the D2 feature branch unmerged.

Do not dispatch remote CI, poll workflows, merge branches or begin D3.

Stop for review.
```
