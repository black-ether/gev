# SE2b.1-D1 — Windows Process Supervision Design

**Status:** design/research only. No production code, host enablement, transport implementation, merge or shared-contract change is included in this deliverable. Prepared for independent architectural review by Codex before implementation.

**Date:** 2026-12-20 (Asia/Shanghai)
**Repository:** `C:\Users\ncode\scripts\gev` · branch `shell-execution` · working baseline `030ce2173953841fdae5fbd9b7ecf3d892436b4d`
**Accepted Unix implementation:** `dd5aab55980e8ccf40fdef7758b8cac3635785f2`
**Accepted shared hardening:** `f5a2736c827957161502f40c22928f2e2291e107`

## 0. Reference verification

All references were checked before designing.

| Reference | Verification |
|---|---|
| Authoritative architecture specification | Present as `C:\Users\ncode\Downloads\SE0-FINAL-AMENDED-SPECIFICATION.md` (SHA-256 `1a518b93…1b0c`, 57,862 bytes). No copy exists in the repository; the Downloads document is the located authoritative original. SE0 A7, A9, A11 and D2/D1/D3 were read. |
| `SE2A3-IMPLEMENTATION-SPEC.md` | Present at `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md` (SHA-256 `b985fe6c…3bb23`). |
| `SE2A3-C2-E1-EVALUATION-HANA.md` | Not present at the literal path in the brief. Located at `C:\Users\ncode\Downloads\SE2A3-C2-E1-EVALUATION-HANA\SE2A3-C2-E1-EVALUATION-HANA.md` (SHA-256 `bf760642…b9f3f`), with its probe/log files in the same directory. No content is missing. |
| `tasks/archive/docs-se2a-integration-obligations-1218-1508.md` | Present, including C1/C2 and host-gate updates. |
| `tasks/archive/fix-se2a3-c2-corrections-1220-0043.md` | Present. |
| `tasks/archive/fix-se2h1-custody-hardening-1220-0152.md` | Present. |
| Repository state | `shell-execution` at `030ce21`; both `dd5aab5` and `f5a2736` are ancestors of `HEAD`. |

**Evidence labels used below:** **[D]** documented Microsoft/contract guarantee; **[P]** experimentally probed on the local Windows machine for this design (isolated probe outside production code, results in §10.3); **[A]** design assumption or decision requiring implementation/CI or Jo's confirmation. Where documentation and probe observation differ, the difference is called out rather than hidden.

---

## 1. Recommended architecture and rationale

### 1.1 Recommendation

Build the Windows foundation as a native supervisor in `ai/src/exec/windows.rs` (`#[cfg(windows)]`) that implements the **same accepted contract** as the Unix foundation, without porting Unix mechanisms:

1. **Containment:** create a private, unnamed, non-inheritable Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and neither `JOB_OBJECT_LIMIT_BREAKAWAY_OK` nor `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`. Every descendant stays in this job (or a descendant job inside its hierarchy) by default. **[D]**
2. **Creation:** call `CreateProcessW` with `CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`, an explicit `STARTUPINFOEXW` handle list containing exactly the child stdin/read and merged stdout+stderr/write handles, explicit absolute application path, explicit absolute cwd, and explicit Unicode environment block. No implicit handle or environment inheritance. **[D]**
3. **Containment before execution:** assign the still-suspended process with `AssignProcessToJobObject(job, process)` and only then call `ResumeThread`. On any pre-resume failure or cancellation, terminate the suspended process and never call `ResumeThread`. **[D]/[P]**
4. **One supervisor thread owns everything:** the supervisor itself performs process waiting, output reads, timeout/cancellation checks, cleanup and proof. There is **no per-command reader thread**. The output reader uses an overlapped read handle and `CancelIoEx`; it never performs a blocking synchronous read and never closes a handle with pending I/O.
5. **Proof of reclamation:** report process cleanup complete only after both (a) the leader exit is observed through its process handle and exit code is obtained, and (b) `QueryInformationJobObject(JobObjectBasicAccountingInformation)` reports `ActiveProcesses == 0`. Successful `TerminateJobObject`, `TerminateProcess`, or `CloseHandle` calls are never accepted as proof by themselves. **[D]/[P]**
6. **Custody:** extract the platform-neutral custody registry state machine (reservation, phases, acknowledgment, bounded retention, shutdown, recorded abandonment, reclaimer orchestration) into a shared module with a platform backend. The Windows backend owns the job/process/reader lease and supplies the Windows cleanup attempt and proof; the Unix backend wraps the accepted `OwnedProcess` cleanup unchanged. No accepted contract semantics are redefined.
7. **Failure isolation:** RAII handles plus a post-creation deposit guard ensure that panic or error paths never resume an unowned process and never silently discard unresolved custody. All unresolved resource ownership is observable, retriable by the single reclaimer, and releasable only by confirmed reclamation or explicit recorded abandonment.

### 1.2 Why this shape

- **Job Object is the native ownership boundary**, not a PID/process-group analogue. It provides atomic descendant membership, job-wide termination including nested child jobs, and resource accounting aggregated through the job hierarchy. **[D]**
- **Suspended creation separates proof of non-execution from observation of execution.** Before a successful `ResumeThread`, user code has not run; this is the Windows equivalent of the Unix fork/exec handshake only for the pre-resume failures, and gives `SpawnFailed` an honest basis. After `ResumeThread` succeeds, the process may have run; no later failure may claim otherwise. **[D]**
- **Explicit handle list is stronger than inheriting all handles and trying to clear flags globally.** It avoids host-wide descriptor leakage without requiring an audit of every unrelated host handle; only the listed child endpoints are inherited. **[D]/[P]**
- **Overlapped named-pipe read with `CancelIoEx` has documented cancellation and completion semantics**. It avoids the unsound assumption that closing a handle from another thread interrupts a blocked read, and avoids a dedicated reader thread whose lifecycle would need joining. **[D]/[P]**
- **`ActiveProcesses == 0` plus leader exit is proof about the owned job tree**, not just the leader. Descendant processes remain in the job and are counted; nested child jobs are included in ancestor accounting/termination. **[D]/[P]**
- **Generic custody core** preserves the SE2-H1 hardening (`settled` idempotence and acknowledgment only on barrier-releasing phases) and avoids a second subtly divergent implementation of bounded retention/backpressure.

### 1.3 Relationship to accepted Unix behaviour

The Windows implementation preserves these accepted semantics, while replacing mechanisms:

| Accepted semantic | Unix mechanism | Windows mechanism |
|---|---|---|
| Dispatch identity and custody | `DispatchId`/`CustodyId`, registry entry per dispatch | Same shared types and generic registry; job handle is not exposed publicly |
| Session execution barrier | `ExecHandle`/`CustodyWatch` + registry phase | Unchanged shared Session code; same `CustodyReport` phases |
| Holder acknowledgment / bounded retention | `holder_observed`, 2× capacity, pre-fork refusal | Same generic registry core; pre-**CreateProcessW** refusal |
| Explicit abandonment | one final budgeted cleanup attempt, terminal `Abandoned`, `resources_not_reclaimed` | Same generic transition; final Windows attempt, pending reader safely retained/leaked if uncancellable |
| Shutdown / unresolved ownership | close admission atomically, cancel, `Drained`/`Outstanding` | Same generic shutdown; Windows cleanup retry backend |
| Structured cleanup failure | PID-free `CleanupFailure`, live member count if known | PID-free failure with job `ActiveProcesses` count if known |
| Output completeness and progress | nonblocking fd + `poll`, bounded final drain, mailbox | Overlapped pipe + event/`CancelIoEx`, bounded final drain, same collector/mailbox (SE2b.3) |
| Panic and ownership transfer | `catch_unwind` emergency cleanup, deposit quarantine, no hidden Drop | Same `catch_unwind`/deposit quarantine discipline; RAII handle closure, no resume without containment |

**Explicitly not reproduced on Windows:** signals/`SIGTERM` grace, process-group enumeration by `/proc`/`proc_pidinfo`, `waitid(WNOWAIT)`, PID-reuse revalidation, `fork` pre-exec restrictions. Windows has immediate job termination and job accounting; there is no graceful termination phase in SE2b.1. **[D]/[A]** If a future requirement demands graceful shutdown of Windows children, that is a separate design question, not a reason to emulate Unix signals incorrectly.

---

## 2. Alternatives considered and rejected

1. **Assign after `CreateProcessW` without `CREATE_SUSPENDED`.** Rejected: shell/user code may run before assignment; assignment failure would leave an uncontained running command, making `SpawnFailed` a lie. Suspension is non-negotiable.
2. **`PROC_THREAD_ATTRIBUTE_JOB_LIST` to assign the job during `CreateProcessW`.** Considered and deferred/rejected for SE2b.1: it is documented only from Windows 10/Server 2016 and moves assignment semantics into a creation attribute, reducing the explicit pre-resume assignment-failure transition the contract and tests require. The accepted SE0 D2 shape explicitly requires suspended creation, assignment, then resume; no need to depend on an additional creation attribute.
3. **Allow breakaway (`BREAKAWAY_OK`/`SILENT_BREAKAWAY_OK`) or fallback to PID-tree termination if assignment fails.** Rejected: breakaway destroys the ownership proof; uncontained fallback violates fail-closed and “never resume unowned”. No PID-based tree kill in SE2b.1.
4. **Treat `TerminateJobObject` success or `CloseHandle(job)` as proof of reclamation.** Rejected. Termination APIs are asynchronous in effect; closing a kill-on-close job has kernel side effects but returns no proof and removes the handle needed for observation. Proof requires leader exit observation plus `ActiveProcesses == 0`.
5. **Use `CreatePipe` + synchronous `ReadFile` on a dedicated reader thread and cancel with `CancelSynchronousIo`.** Rejected: requires a per-command thread handle with `THREAD_TERMINATE` access; `CancelSynchronousIo` returns `ERROR_NOT_FOUND` when no I/O is pending (a race window between state transitions), and cancellation may complete the operation normally or asynchronously; joining and missed-cancel windows complicate bounded shutdown. Microsoft explicitly warns that `PeekNamedPipe` on a synchronous handle in a multi-threaded process can block, so polling with `PeekNamedPipe` is not a safe substitute for true overlapped I/O. **[D]**
6. **Close the output handle from another thread to interrupt a blocked read.** Rejected: not a documented interruption guarantee for a pending read, can corrupt/complete pending I/O with reused memory, and violates the accepted A9/B3 reader-reclamation requirement.
7. **Overlapped named pipe with an I/O completion port / thread pool.** Rejected as unnecessary machinery for one outstanding read per command. A single manual-reset event in the supervisor thread gives deterministic cancellation/completion handling without an extra port handle or worker threads.
8. **Duplicate the Unix custody registry into `windows.rs`.** Rejected: the registry carries hard-won acknowledgment/eviction/backpressure/shutdown semantics (including SE2-H1). Duplicating it risks divergence. Extract the neutral state machine and keep only lease/cleanup/proof platform-specific.
9. **Use process IDs or `JobObjectBasicProcessIdList` as the public or primary custody identity.** Rejected: PIDs can be reused and are not a portable identity; `ActiveProcesses` accounting is the required proof primitive and is nested-job-aware. PID lists may be used only as diagnostic detail, never as the public key or alternate proof.
10. **Read Unix-like stdin from the parent console or omit explicit environment.** Rejected: stdin must be EOF, and the child environment must be exact and explicit; NUL fallback was unnecessary, and an inherited console/environment would violate the shared contract.

---

## 3. API and dependency inventory

### 3.1 `windows-sys` features

Existing `ai/Cargo.toml` target-gated dependency:

```toml
windows-sys = { version = "=0.61.2", features = [
  # existing:
  "Win32_Foundation",
  "Win32_Security",
  "Win32_Security_Authorization",
  "Win32_Storage_FileSystem",
  "Win32_System_Threading",
  # added by SE2b.1 (SE0 A11 named these three):
  "Win32_System_JobObjects",
  "Win32_System_Pipes",
  "Win32_System_IO",
] }
```

No new crate is required. The three named additions match SE0 A11. `ConnectNamedPipe` and `TransactNamedPipe` in `windows-sys` are gated on `Win32_System_IO`; `CreateNamedPipeW` is gated on `Win32_Security` + `Win32_Storage_FileSystem`, both already present; `CreatePipe` is gated on `Win32_Security`.

**Test-diagnostic feature (not a production API dependency):** thread-count leak assertions need thread enumeration, which no currently enabled feature exposes. Proposal: enable `Win32_System_Diagnostics_ToolHelp` (`CreateToolhelp32Snapshot`, `Thread32First`, `Thread32Next`) for tests, either on the existing target dependency or as a Windows-only dev-dependency feature (Cargo resolver 2). Justification: no new crate; `GetProcessHandleCount` is already available under `Win32_System_Threading` for handle counts, but thread enumeration has no equivalent already-enabled API. If review prefers no extra feature, the thread baseline test can use a test-only thread-creation/exit counter plus handle-count assertions, with the explicit caveat that it is weaker than OS snapshot proof.

### 3.2 Exact APIs by role

| Role | APIs / structures / constants | Feature |
|---|---|---|
| Job creation/limits | `CreateJobObjectW`, `SetInformationJobObject`, `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, `JOBOBJECT_BASIC_LIMIT_INFORMATION`, `JobObjectExtendedLimitInformation`, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | `Win32_System_JobObjects` (+ `Win32_Security` for `CreateJobObjectW`) |
| Assignment/proof/termination | `AssignProcessToJobObject`, `IsProcessInJob`, `QueryInformationJobObject`, `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION`, `JobObjectBasicAccountingInformation`, `TerminateJobObject` | `Win32_System_JobObjects` |
| Process creation | `CreateProcessW`, `STARTUPINFOEXW`, `STARTUPINFOW`, `PROCESS_INFORMATION`, `CREATE_SUSPENDED`, `EXTENDED_STARTUPINFO_PRESENT`, `CREATE_UNICODE_ENVIRONMENT`, `STARTF_USESTDHANDLES` | `Win32_System_Threading` (+ `Win32_Security` for `SECURITY_ATTRIBUTES` parameters) |
| Explicit inheritance | `InitializeProcThreadAttributeList`, `UpdateProcThreadAttribute`, `DeleteProcThreadAttributeList`, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, `SetHandleInformation`, `HANDLE_FLAG_INHERIT`, `GetHandleInformation` | `Win32_System_Threading` / `Win32_Foundation` |
| Process lifecycle | `ResumeThread`, `TerminateProcess`, `GetExitCodeProcess`, `WaitForSingleObject`, `GetCurrentProcessId`, `GetProcessHandleCount`, `STILL_ACTIVE`, `WAIT_OBJECT_0`, `WAIT_TIMEOUT`, `WAIT_FAILED` | `Win32_System_Threading` / `Win32_Foundation` |
| Handles | `CloseHandle`, `GetLastError` | `Win32_Foundation` |
| Output pipe | `CreateNamedPipeW`, `PIPE_ACCESS_INBOUND`, `FILE_FLAG_OVERLAPPED`, `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_TYPE_BYTE`, `PIPE_READMODE_BYTE`, `PIPE_WAIT`, `PIPE_REJECT_REMOTE_CLIENTS`, `ConnectNamedPipe`, `CreateFileW`, `GENERIC_WRITE`, `FILE_SHARE_READ`, `FILE_SHARE_WRITE`, `OPEN_EXISTING`, `ERROR_PIPE_CONNECTED` | `Win32_System_Pipes`, `Win32_System_IO`, `Win32_Security`, `Win32_Storage_FileSystem` |
| Stdin pipe | `CreatePipe`, `ReadFile`/`WriteFile` (Storage::FileSystem) | `Win32_System_Pipes`, `Win32_Storage_FileSystem`, `Win32_Security` |
| Overlapped I/O | `OVERLAPPED`, `ReadFile`, `GetOverlappedResult`, `CancelIoEx`, `CreateEventW`, `ResetEvent`, `WaitForSingleObject`, `ERROR_IO_PENDING`, `ERROR_OPERATION_ABORTED`, `ERROR_BROKEN_PIPE`, `ERROR_NO_DATA`, `ERROR_NOT_FOUND` | `Win32_System_IO`, `Win32_Storage_FileSystem`, `Win32_System_Threading`, `Win32_Foundation` |
| Test thread snapshot (optional) | `CreateToolhelp32Snapshot`, `TH32CS_SNAPTHREAD`, `Thread32First`, `Thread32Next`, `THREADENTRY32` | `Win32_System_Diagnostics_ToolHelp` |

`ConnectNamedPipe` succeeds immediately when the client already connected? **[P]** It returned `FALSE` with `ERROR_PIPE_CONNECTED` (535) after `CreateFileW` connected first. The implementation must treat `ERROR_PIPE_CONNECTED` as success, not failure. `CreateNamedPipeW` name collision/first-instance failure gets a bounded retry with a new unique name; no silent fallback to synchronous pipes.

### 3.3 Proposed internal Rust API (SE2b.1)

```rust
// ai/src/exec/windows.rs — Windows-only foundation
pub struct WindowsProcessSpec {
    pub execution_id: ExecutionId,
    pub application: PathBuf,       // pinned absolute executable; not resolved here
    pub command_line: Vec<u16>,     // mutable UTF-16 command line, NUL-terminated
    pub cwd: PathBuf,               // effective absolute cwd
    pub environment_block: Vec<u16>,// UTF-16 double-NUL-terminated complete env block
    pub timeout: Duration,
    pub timeout_clamped: bool,
}

pub fn execute_process<F>(spec: WindowsProcessSpec, control: ExecControl, on_output: F) -> ExecResult
where F: FnMut(&[u8]);
pub fn execute_process_full<F>(...) -> (ExecResult, Option<DrainReport>);
pub(crate) fn execute_process_registered<F>(..., reservation: CustodyReservation<WindowsBackend>) -> ...;
```

- SE2b.1 validates that `application`/`cwd` are non-empty absolute paths with no NUL, `command_line` is NUL-terminated with no interior NUL, `environment_block` is a well-formed double-NUL block, and the timeout is representable; exact quoting, environment sorting/block construction, executable checks and shell transport belong to SE2b.2 (`windows_shell.rs`).
- `DrainReport`/`DrainStop` are the neutral stream accounting types currently declared in `unix.rs`; SE2b.1 should move or re-export them so both platforms share the same `StreamCaptureReport` conversion. Existing Unix public paths/tests must remain source-compatible.
- The generic custody module (`ai/src/exec/custody.rs`) exposes a backend boundary with this minimum shape (names may be adjusted during extraction without changing behavior):

```rust
pub(crate) struct BackendAttempt {
    pub phase: CustodyPhase,       // Reclaimed / OwnershipLost / Unresolved / Failed
    pub leader_exit_known: bool,
    pub live_members: Option<usize>,
    pub last_error: Option<String>,
    pub historical_error: Option<String>,
    pub finished: bool,            // true when the unified sequence ran to its natural end
}

pub(crate) trait CustodyBackend: Send + 'static {
    type Lease: Send + 'static;
    /// One unified, budget-bounded cleanup attempt. No registry lock is held across this call.
    fn attempt(&self, lease: &mut Self::Lease, budget: Duration) -> BackendAttempt;
    /// Make later Drop of a settled/reaped lease non-destructive (no hidden cleanup attempt).
    fn make_inert(&self, lease: &mut Self::Lease);
}
```

  `CustodyRegistry<B>` carries the accepted state machine and reclaimer loop, including `catch_unwind` around attempts and lease quarantine on panic; `unix.rs` wraps the existing `cleanup_owned_with_budget` behavior behind `UnixBackend` (attempt count/phase/report publication remains in the shared core); `windows.rs` supplies `WindowsBackend` whose lease owns the job/process handles and any unconfirmed pending-reader state. `B` is a zero-sized/stateless adapter or hold a cloneable handle needed only for backend calls. Public `CustodyId`, `CustodyPhase`, `CustodyReport`, `ShutdownOutcome`, `CustodyWatch` and `ShellExecutor` remain unchanged.

---

## 4. Process and reader ownership

### 4.1 Output reader selection and lifecycle

**Selected approach: one outstanding overlapped `ReadFile` on a named-pipe server read handle, supervised on the supervisor thread, with `CancelIoEx` and event-based completion.**

Pipe construction **[D]/[P]**:
- Parent creates the read end with `CreateNamedPipeW` (`PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE`, byte type/read mode, blocking wait mode, one instance, `PIPE_REJECT_REMOTE_CLIENTS`, default security, unique `\\.\pipe\gev-exec-<pid>-<counter>-<attempt>` name).
- Parent creates the child write end with `CreateFileW` (`GENERIC_WRITE`, share read/write, `OPEN_EXISTING`, synchronous flags = 0). This endpoint is deliberately synchronous so the child's CRT/shell `WriteFile` uses normal blocking-pipe semantics; a handle opened `FILE_FLAG_OVERLAPPED` is unsafe for a child that calls `WriteFile` with a NULL `OVERLAPPED`. **[D]/[P]**
- `ConnectNamedPipe` is called after client creation; `TRUE` or `FALSE`/`ERROR_PIPE_CONNECTED` is accepted. **[P]**
- The child write handle is made inheritable only for the `CreateProcessW` call and appears in the explicit handle list; the parent closes its copy immediately after `CreateProcessW` returns. The server read handle is never inheritable.

Reader state machine:
1. **Idle:** no I/O outstanding. Before issuing, reset the manual-reset event and build a stable heap-owned `PendingRead { OVERLAPPED, event, buffer: Box<[u8; OUTPUT_READ_CHUNK]> }`. The addresses must not move while I/O is pending.
2. **Issue:** call `ReadFile(server, buffer, len, NULL, &mut overlapped)` (for an overlapped handle, `lpNumberOfBytesTransferred` is NULL and the OVERLAPPED pointer is mandatory). `TRUE` means completed synchronously: call `GetOverlappedResult(..., FALSE)` for byte count. `FALSE` with `ERROR_IO_PENDING` enters **Pending**. `FALSE` with `ERROR_BROKEN_PIPE`/`ERROR_NO_DATA` is clean EOF; other errors are read errors (set `capture_failed`, stop with `ReadError`).
3. **Pending:** supervisor checks cancellation/deadline/leader state, then waits with `WaitForMultipleObjects([process_handle, completion_event], false, slice)` (or `WaitForSingleObject(process_handle, slice)` when no read is pending) for at most `SUPERVISOR_POLL_SLICE` (10 ms). Cancellation is an `AtomicBool`, not a waitable handle, so the bounded slice remains the cancellation-responsiveness bound. When the read event signals, `GetOverlappedResult(..., FALSE)` yields bytes, EOF (`ERROR_BROKEN_PIPE`/`ERROR_NO_DATA`), cancellation (`ERROR_OPERATION_ABORTED`) or a read error. `GetOverlappedResult` with `bWait=TRUE` is never called on the supervisor thread without a preceding bounded wait; `WAIT_FAILED` maps to an `Uncertain`/`Failed` supervision state, not a silent retry.
4. **Stop while Pending:** call `CancelIoEx(server, &overlapped)`, then wait on the event with the remaining bounded budget. Regardless of `CancelIoEx`'s return, completion must be reaped: `ERROR_NOT_FOUND` can mean the operation completed/raced; a successful completion that raced cancellation may contain bytes and must be accounted for. If completion is not confirmed within the bound, the read is **not** closed and the buffer/OVERLAPPED are **not** freed; the reader is transferred into the Windows lease for custody retention (see §5). The handle is never closed while pending.
5. **EOF:** named-pipe EOF is `ERROR_BROKEN_PIPE`/`ERROR_NO_DATA` (and a success transfer of zero bytes is treated as EOF defensively). Data buffered before close is returned before the EOF error. **[P]**
6. **Final drain:** after the process cleanup attempt, permit at most `FINAL_DRAIN_BOUND` (100 ms) and `FINAL_DRAIN_MAX_BYTES` (1 MiB), using the same pending-read loop. Stop on clean EOF, byte cap, deadline, read error, or unconfirmed cancellation. A writer that is not in the job (escaped/broker-held write handle) can prevent EOF; the deadline/cap stops capture and reports incomplete/lower-bound accounting. Cancellation initiated by our own deadline/cap is `Deadline`/`Cap`, not `ReadError`; a genuine read failure is `ReadError` with `capture_failed` retained.
7. **Panic backstop:** `OutputReader::drop` attempts `CancelIoEx` + bounded wait if a read is pending; if completion cannot be confirmed, it leaks the stable pending allocation and handle rather than freeing memory or closing a handle with outstanding I/O. Normal paths explicitly settle reader state before returning; Drop is only a backstop. The reader handle is not held by a second thread, so “reader joined” is satisfied by the supervisor owning it to a confirmed Idle/closed state.

**Why not `PeekNamedPipe` on synchronous `CreatePipe`:** the probe confirmed its single-threaded behaviour (`Peek` reports availability without blocking, `ReadFile` returned 5 available bytes immediately with writer open, and close produced `ERROR_BROKEN_PIPE`), but Microsoft's own documentation notes `PeekNamedPipe` can block on a synchronous handle in a multi-threaded application. Rust hosts are multi-threaded; relying on that caveat for a bounded reader is not acceptable. **[D]/[P]**

**Accounting and completeness:** `StreamCaptureReport` preserves the accepted distinction between excerpt retention and stream capture. `Eof` is reported only on clean EOF; `Cap`, `Deadline` and `ReadError` set `unobserved_remaining_possible = true`; observed bytes handed to the collector or discarded at the cap are exact for what was observed, and all totals are explicitly lower bounds when remaining output is possible. Data observed during a cancellation race is handed within the cap or counted as discarded observed bytes; it is never silently dropped.

### 4.2 Process containment handle ownership table

| Resource (creation API) | Inheritable? | Initial owner | Transfer condition | Closure / responsibility | Failure notes |
|---|---|---|---|---|---|
| Job Object handle (`CreateJobObjectW(NULL, NULL)`) | No — NULL attributes gives a non-inheritable handle **[D]** | Supervisor / `WindowsLease` | Moves by value to registry reclaimer on unresolved cleanup, or to registry quarantine on panic/transfer-unconfirmed | Closed only after confirmed process-tree reclamation; on explicit `Abandoned`, record first then close (kernel kill-on-close may asynchronously terminate leftovers, not claimed as proof); retained open while unresolved custody exists | Close before process creation on pipe/attr/preflight failure; never inherited |
| Leader process handle (`PROCESS_INFORMATION.hProcess`) | No (NULL process attributes) | Supervisor / `WindowsLease` | Stays with lease if process/cleanup unresolved; otherwise closed after exit code is captured | Used for `WaitForSingleObject`, `GetExitCodeProcess`, and `TerminateProcess` only in the uncontained-suspended case; closed after exit observed or after confirmed job settlement | Holding it does not substitute for job proof; probe showed it does not prevent `ActiveProcesses` dropping **[P]** |
| Leader thread handle (`PROCESS_INFORMATION.hThread`) | No (NULL thread attributes) | Supervisor spawn guard | Never transferred to registry | Closed immediately after the single `ResumeThread` decision (success or failure); not needed for process termination/wait | Never inherited; no thread join exists because this is child thread handle, not a Rust worker |
| Output read end (named-pipe server, `CreateNamedPipeW`) | No (explicitly cleared/uninherited) | Supervisor `OutputReader` / `WindowsLease` | Transfers into lease only if pending I/O or reader cancellation is unconfirmed | Closed only after no read is pending and final drain/stop is complete; pending reader retained in lease/quarantine | Never closed while `Pending`; unique name collision retries bounded |
| Output write end (synchronous client, `CreateFileW`) | Marked inheritable immediately before creation, listed in `HANDLE_LIST` | Spawn guard in parent; child receives a copy | None after `CreateProcessW` success; parent copy closed immediately | Parent closes its copy before assignment/resume; on any failure before that, closes in guard | If parent keeps it, EOF never arrives; closing parent copy is mandatory even though child is suspended |
| Stdin read end (`CreatePipe` read handle) | Marked inheritable only for creation, listed in `HANDLE_LIST` | Spawn guard; child receives a copy | None after creation success; parent copy closed immediately | Parent closes its copy after `CreateProcessW` success; on failure guard closes | Child sees EOF only after parent closes write end and its own read copy |
| Stdin write end (`CreatePipe` write handle) | No | Spawn guard / supervisor | Never transferred; closed before resume or immediately after creation | Close after `CreateProcessW` success and before `ResumeThread`; on failure guard closes | Holding it would give child open stdin instead of EOF |
| Overlapped completion event (`CreateEventW(NULL, ...)`) | No | `OutputReader` / lease when pending | Stays with pending reader state | Closed after no pending I/O remains and reader handle is closed | Manual-reset; reset before each issue |
| Attribute list memory (`InitializeProcThreadAttributeList` allocation) | N/A (memory, not handle) | Spawn guard | Never transferred | `DeleteProcThreadAttributeList` after `CreateProcessW` returns or on every error path; cannot be freed while attribute list used | Handle-list array must outlive `CreateProcessW`/attribute list lifetime and remain stable **[D]** |

All parent handles not listed in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` are not inherited even if some unrelated host handle happens to be inheritable. **[D]** The listed handles must be inheritable and must not be pseudo-handles (job/process/thread/event/server handles are therefore never listed).

### 4.3 Reader and custody-resource ownership table

| Resource / state | Owner while active | Ownership on unresolved cleanup | Panic / unwind handling | Abandon handling |
|---|---|---|---|---|
| Output server handle + `OVERLAPPED` + 8 KiB buffer + event | Supervisor thread `OutputReader` | Moved into `WindowsLease` only if pending I/O cannot be canceled/confirmed or final reader state cannot settle; not a public handle | `OutputReader::drop` cancels and waits bound; unconfirmed state is leaked safely and recorded as failed custody, never freed with pending I/O | Record `Abandoned` with `resources_not_reclaimed: true`; pending allocation/handle intentionally retained/leaked; no double close |
| Job/process handles | Supervisor / lease | Move by value into reclaimer or registry quarantine; job handle kept open while unresolved | Deposit guard quarantines lease; no hidden second cleanup; job handle closure triggers kill-on-close only when deliberately abandoned/settled | Recorded `Abandoned`; close job/process handles after recording; kernel kill-on-close is not claimed as proof |
| Pending reader on a non-custody pre-spawn failure | Spawn guard | No child process exists; no custody entry retained | Guard cancels only if I/O was somehow issued; normally no read exists before resume | N/A; pre-spawn returns `SpawnFailed`/`Cancelled` with `CleanupStatus::Complete` |
| Custody registry entry (`CustodyId`, dispatch, phase, attempts, report) | Shared generic registry core | Retained in registry/quarantine; registry core outlives executor facade | Deposit publishes queryable `Failed`/`Unresolved`; entry stays barrier-held; no untracked reclamation thread | Only recorded `Abandoned` (or later confirmed `Reclaimed`) releases barrier; holder acknowledgment required for eviction |

---

## 5. Lifecycle and failure-state transitions

### 5.1 Normal lifecycle

```text
Preflight (cancel/timeout/wide buffers)
  -> JobCreated (KILL_ON_JOB_CLOSE, no breakaway)
  -> PipesAndAttributesReady (stdin read + output write inheritable/list)
  -> CreateProcessW(CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT)
  -> HandleGuard/Lease constructed; parent child-end copies closed; attribute list deleted
  -> AssignProcessToJobObject(job, process)
  -> [cancel check before resume]
  -> ResumeThread(thread) == previous count 1; close thread handle
  -> Supervising (WaitForSingleObject(process, slice) + bounded overlapped output loop)
  -> Terminal cause: natural leader exit | cancel | timeout | uncertain
  -> Cleanup: observe leader exit, TerminateJobObject if job not empty, bounded settle
  -> Proof: leader exited and ActiveProcesses == 0
  -> Final drain (bounded) + reader close
  -> Settle reservation / publish result
```

- **Timeout domain:** the monotonic deadline starts before preparation/first spawn work (`Instant::now().checked_add(spec.timeout)`), exactly as Unix. Overflow is rejected pre-spawn as `SpawnFailed`. Cleanup/drain are bounded after the deadline and never extend the command deadline claim. **[D]**
- **Normal leader exit with surviving descendants:** detect leader exit via its process handle and capture exit code; record `Exited(code)`; then cleanup terminates remaining job occupants (`TerminateJobObject`) and confirms `ActiveProcesses == 0`. The command outcome remains `Exited(code)`; cleanup is independent. **[P]** (probe: leader exited with `ActiveProcesses == 1` descendant; termination then brought count to 0).
- **Cancellation after successful resume:** detect in supervision loop, terminate job, prove reclamation, return `Cancelled`; process may have executed briefly. Never call this `SpawnFailed` or claim nothing ran. **[D]**
- **Pre-resume cancellation:** after `CreateProcessW`/assignment and before `ResumeThread`, check cancellation at the defined safepoints; abort the suspended process (job termination if assigned, else `TerminateProcess`), prove termination, return `Cancelled`. User code never ran because `ResumeThread` was never called successfully. **[D]**
- **Timeout before resume:** do not resume; abort suspended process, return `TimedOut` only after the same cleanup proof. **[A]** (This is rare but deterministic; `TimedOut` does not imply the command executed.)

### 5.2 Deterministic terminal precedence (Windows)

Mirroring the accepted Unix ordering, with Windows-specific pre-resume states:

1. Cancellation already set before any spawn preparation or `CreateProcessW` returns `Cancelled` with no process and `CleanupStatus::Complete`.
2. A failure before successful `ResumeThread` (including job/limit/pipe/attribute failure, `CreateProcessW` failure, `AssignProcessToJobObject` failure, or `ResumeThread` failure) returns `SpawnFailed`, except cancellation observed at a defined pre-resume safepoint returns `Cancelled`. In both cases user code provably did not run (never successfully resumed).
3. A natural leader exit observed in the supervision loop (`Exited(code)`) wins over cancellation and timeout noticed in the same iteration.
4. Explicit cancellation wins over timeout when both are pending in the same iteration for a still-running leader.
5. A monotonic deadline expiry returns `TimedOut` when the leader is still running and cancellation was not observed first.
6. Wait/query/exit-code failures or inconsistent state after successful resume return `Uncertain`; after a pre-resume failure they remain `SpawnFailed` (if no resume occurred) and cleanup failure is reported separately.

On `ResumeThread`: return `1` is the expected success (decrement 1→0, thread runs). Return `(DWORD)-1` is failure: process is still suspended, abort and treat as pre-resume failure. Return `>1` means still suspended (unexpected external interference): fail closed, abort, treat as spawn/resume failure. Return `0` means the thread was not suspended (unexpected; it may have been running): do not claim non-execution; terminate/cleanup and report `Uncertain` if state cannot be established. **[D]/[A]**

### 5.3 Cleanup algorithm and proof

One unified Windows cleanup sequence is used by supervisor, emergency unwind, registry reclaimer, and abandonment:

1. **Uncontained suspended process (`contained == false`, assignment failed):** no descendants are possible because it was never resumed. If its process handle is not signaled, call `TerminateProcess(hProcess, cleanup_code)`. Wait bounded (settle bound) for `WaitForSingleObject(hProcess, ...)` to signal and `GetExitCodeProcess` to succeed. Confirmed exit is reclamation proof for this process object. If unconfirmed, report `Unresolved`/`Failed` with `leader_exit_known` truthful and retain the process handle in the lease.
2. **Job-contained process (`contained == true`):**
   - Observe leader exit without assuming job termination: `WaitForSingleObject(hProcess, 0)` / bounded waits; on signaled, `GetExitCodeProcess` records exit code (unless cleanup itself is terminating the process, in which case the command outcome was already fixed). If wait/exit-code fails, `leader_exit_known=false`.
   - Query job accounting (`JobObjectBasicAccountingInformation`). If query fails with handle-invalid / access-loss, record `OwnershipLost` and stop attempting operations on that handle; do not guess with PIDs. If query fails transiently, record `Unresolved` and retain lease.
   - If leader is still running or `ActiveProcesses > 0`, call `TerminateJobObject(job, cleanup_exit_code)` (this terminates the job and nested child jobs). Do not treat success as proof. Poll/wait within `KILL_SETTLE_BOUND` (500 ms) until **leader handle signaled AND `ActiveProcesses == 0`**; query accounting on every settle iteration. If no live members remain but leader handle is not signaled, that is inconsistent → unresolved.
   - Confirmed proof requires both conditions and successful accounting query. Then record exit code if needed, close process handle, close job handle, and report `Complete`/`Reclaimed`. Closed handles are not proof; they are closed only after proof.
   - If bound expires with `ActiveProcesses > 0` (count recorded as `live_members`), or with query unavailable (`None`), report `CleanupStatus::Failed` with `resources_not_reclaimed: true`, phase `Unresolved` (retryable) or `Failed`/`OwnershipLost` as applicable, and transfer the lease (job/process handles and any pending reader state) to the registry reclaimer.

- **Structured failure fields:** `reason` is content-free/PID-free (e.g. “job still had N active process(es) after termination settlement”, “job accounting unavailable”, “leader exit could not be observed”); `leader_exit_known` comes only from observed exit; `live_members` is `Some(ActiveProcesses)` when query succeeded, else `None`; `attempts` follows accepted per-report/cumulative semantics; `resources_not_reclaimed` true.
- **`SurvivorsPossible` / external processes:** Microsoft documents that processes created by `Win32_Process.Create` are not associated with the parent's job, and broker/out-of-proc services can be outside the job. Like Unix `setsid` escapees, these are outside owned containment and cannot be excluded from a Windows job proof. The accepted Unix cleanup never emits `SurvivorsPossible` after confirmed group settlement; Windows should likewise report `Complete` when the *owned job* is confirmed empty, and documentation must state that unowned/broker-spawned processes cannot be excluded. (See §9 for confirmation.)

### 5.4 Failure / race transition table

| Situation | Transition and ownership | Outcome / cleanup / custody | Proven execution status |
|---|---|---|---|
| Validation/wide-buffer/timeout overflow failure before job/process | No process; reservation guard cancels or entry removed; all handles closed | `SpawnFailed`, `CleanupStatus::Complete`, no custody token | **Proven not executed** |
| Job creation/set-limit/pipe/attribute/CreateProcessW failure | No process created (or `CreateProcessW` returned failure); close all handles; reservation `cancel_no_spawn` | `SpawnFailed`, `Complete`, no token | **Proven not executed** |
| Assignment failure after suspended creation | Never resume; terminate suspended child with `TerminateProcess`; wait bounded; if confirmed close process/thread/job; if unconfirmed retain process handle in lease/quarantine | Confirmed: `SpawnFailed`, `Complete`, no token. Unconfirmed: `SpawnFailed`, `Failed`/`Unresolved`, `custody_id Some`, barrier held | **Proven not executed** (never successfully resumed); resource custody may be unresolved |
| Cancellation observed after assignment before resume | Never resume; `TerminateJobObject` (or `TerminateProcess` if assignment failed), wait for job/leader proof | Confirmed: `Cancelled`, `Complete`, no token; unconfirmed: `Cancelled`, `Failed`, token retained | **Proven not executed** |
| Resume failure | Process still suspended (or return 0 ambiguous); fail closed, terminate job/process, prove; retain lease if unconfirmed | `(DWORD)-1`/`>1`: `SpawnFailed`; return 0: `Uncertain`; cleanup/proof as above | `(DWORD)-1`/`>1` proven not executed; return 0 uncertain |
| Cancellation racing with assignment | Assignment call completes/fails independently; check cancel immediately after assignment and before resume; if set, abort suspended | `Cancelled` if pre-resume abort; if assignment failed first, `SpawnFailed`; both never resume | No user code if pre-resume abort; deterministic ordering is the safepoint sequence |
| Cancellation racing with ResumeThread / after resume success | Once `ResumeThread` succeeds, never claim non-execution; supervision notices cancel, terminates job, proves cleanup | `Cancelled`, cleanup Complete or Failed/token | **May have executed** (uncertain execution; not retryable as “never ran”) |
| Panic before process creation | Reservation guard drops/cancels; handles RAII close; no process | Panic unwinds; no `ExecResult`; no custody entry | None started |
| Panic after suspended creation before containment | Guard/deposit established immediately after `CreateProcessW`; unwind emergency path terminates suspended child; if unconfirmed deposits lease into registry quarantine | Panic unwinds; entry becomes queryable `Failed`/`Unresolved` with token/barrier; never resumes | Never resumed; proven not executed, but custody may remain |
| Panic after containment / after resume (including consumer panic) | `catch_unwind`; panic consumer never invoked again; discard sink; cancel pending read, terminate job, bounded cleanup; confirmed → `Reclaimed`; unconfirmed → deposit/quarantine `Failed`; original panic resumes | Panic unwinds; no fabricated `ExecResult`; unresolved custody queryable; barrier held if custody remains | After resume success: **may have executed**; before resume: not resumed |
| Panic at ownership-transfer boundary (transfer to reclaimer/quarantine) | Lease moved by value into registry message/quarantine; no source Drop cleanup; transfer failure quarantines lease under registry ownership; no untracked thread | Entry terminal `Failed`/`Unresolved`, report retained until holder ack/abandon; reclaimer attempt panics caught and quarantined | Execution status unchanged from terminal cause |
| Termination/reclamation failure | `TerminateJobObject`/`TerminateProcess`/wait/query fails, or `ActiveProcesses > 0` at bound; lease retained with job/process handles; reclaimer retries same sequence; ownership loss stops retries | Command outcome unchanged (e.g. `Exited`/`TimedOut`/`Cancelled`); `CleanupStatus::Failed`; phase `Unresolved` (retryable) or `OwnershipLost` (terminal); token `Some`; barrier held | Depends on terminal cause; **not confirmed reclaimed** |
| Reader cancellation failure (pending I/O not reaped by bound) | Never close handle/free OVERLAPPED; include pending reader state in lease quarantine; cleanup fails; reclaimer/abandon retry/retain | `Failed`/`Unresolved`, token `Some`, barrier held; explicit abandon records not reclaimed and safely leaks pending state rather than closing pending I/O | Execution outcome already fixed; capture incomplete/unobserved possible |
| Reader cancellation race (data arrives while canceling) | Reap completion; if success with bytes, hand within cap or count as `discarded_observed`; if aborted, stop; EOF only on broken pipe after data drained | Stream stop `Cap`/`Deadline`/`Eof` as actual; counts remain honest lower bounds | Unchanged |
| Executor shutdown racing admission | Generic registry closes admission atomically under map lock; reservation checks closed under same lock; active controls canceled; pre-spawn reservations cancel without custody; in-flight cleanup driven until deadline | `Drained` only when no unresolved custody; otherwise `Outstanding` structured entries; no new spawn after closure | Not applicable |
| Nested Job incompatibility / restrictive parent job | `AssignProcessToJobObject` fails (terminating parent, process limit, access/session restriction, pre-Win8 single-job host, etc.); fail closed, never resume, abort suspended child; no uncontained fallback | `SpawnFailed` with content-free OS error; cleanup confirmed or custody retained as assignment-failure row | **Proven not executed** |
| Job accounting says 0 but leader handle not signaled / GetExitCodeProcess fails | Treat as inconsistent, do not report Complete; attempt termination/retain lease | `CleanupStatus::Failed`/`Unresolved`; token retained; leader_exit_known false unless observed | Outcome depends on terminal cause; not confirmed settled |
| Job handle invalid / membership contradiction | `OwnershipLost` terminal; stop all job operations; do not target PIDs; retain report/barrier until abandonment | `CleanupStatus::Failed`/`OwnershipLost`; token retained | No identity reuse/guess |

### 5.5 Which failures require custody retention

Custody retention (a published token and barrier-held registry entry, rather than an ordinary error return with `Complete`) is required whenever **any created OS resource ownership cannot be released with proof**:

- After `CreateProcessW` has succeeded, even if user code was never resumed: if suspended-process termination/wait is not confirmed (assignment failure or pre-resume abort), retain the process handle (or job handle if contained) as unresolved custody; outcome may still be `SpawnFailed` because non-execution is proven independently.
- After successful resume: any cleanup/proof failure (termination API failure, `ActiveProcesses` nonzero at bound, accounting/query failure preventing proof, ownership loss) retains job/process handles and reports `Failed`.
- Any unconfirmed output-reader cancellation or pending-I/O state that prevents safe handle closure retains the reader state in the lease. It is part of resource custody even though it is not process custody; `live_members` may be zero and the failure reason names the reader.
- Any panic that prevents explicit settlement deposits the lease into registry quarantine; it is never represented as reclaimed by default.
- Pre-spawn failures (before `CreateProcessW` succeeds) never create custody: all handles are local and closable, and the reservation is canceled without history.
- A job object whose owned tree is confirmed empty but whose reader handle has a proven no-pending state can be closed with `Complete`; an external writer outside the job only makes stream capture incomplete, not process custody unresolved.

---

## 6. Shared versus platform-specific component boundaries

| Component | Disposition | Reason |
|---|---|---|
| `ai/src/exec/mod.rs` contract types/traits (`ExecResult`, `ExecOutcome`, `CleanupStatus`, `CustodyId/Phase/Report`, `ShellExecutor`, `ExecControl`, `ExecHandle`, `CustodyWatch`, grammar, env policy, logger helpers) | **Reuse unchanged** | Platform-neutral accepted contract; Windows must conform, not extend or reinterpret it. `env_names_equal` and Windows-safe `BASH_FUNC_*%%` matching already handle platform differences. |
| `ai/src/exec/collector.rs` (`BoundedCollector`, sanitisation, redaction, snapshots) | **Reuse unchanged** in SE2b.3 | Pure byte-stream component with no OS dependency; same bounds and redaction guarantees. SE2b.1 does not integrate it yet. |
| `ai/src/session.rs` approval/barrier/custody/records integration | **Reuse unchanged** in SE2b.3 | Session is executor-agnostic through `ShellExecutor`; Windows must not add Session special cases. |
| `ai/src/exec/mock.rs` | **Reuse unchanged** | Test double parity/contract tests. |
| `UnixProcessSpec`/`execute_process*`, `fork`/`exec`/`setsid`/signals, `/proc`/macOS enumeration, `OwnedProcess` Drop/cleanup, Unix `OutputReader`/`poll` | **Remain Unix-specific** in `unix.rs` | Depends on POSIX process groups, fork safety, signals and platform enumeration. Do not mechanically port. |
| Unix shell resolution/transport (`resolve_unix_shell`, invocation args, Unix env byte validation/recheck, `UnixShellExecutor` transport parts) | **Remain Unix-specific** in `unix_shell.rs` | POSIX shell/path/`access` semantics; Windows equivalents belong to SE2b.2. |
| Custody registry state machine, entry phases, reservation/rollback, holder acknowledgment, eviction/backpressure, shutdown, abandonment transition, reclaimer scheduler/quarantine core | **Extract to platform-neutral `ai/src/exec/custody.rs`** during SE2b.1; Unix wraps with backend preserving exact behavior | Subtle cross-cutting contract; SE2-H1 already hardened it. Duplicating risks divergence. Extraction must keep all existing Unix tests and public paths passing. |
| `DrainReport`/`DrainStop` and `StreamCaptureReport` conversion | **Extract/re-export neutral types** (e.g. `exec/mod.rs` or `exec/supervision.rs`) in SE2b.1; keep Unix re-exports | Both platforms produce the same stream-completeness accounting; not a Unix mechanism. |
| Progress mailbox/throttling (`ProgressMailboxGuard`, map, snapshot throttle, collector finish) currently inside `unix_shell.rs` | **Extract at SE2b.3** to shared executor runner/progress helper; Unix and Windows executors use it | Avoids duplicating the accepted per-dispatch mailbox/coalescing/throttle behavior. Not needed for SE2b.1 supervision foundation. |
| Windows Job Object, `CreateProcessW`/attribute list, handle wrappers, named-pipe overlapped reader, Windows cleanup/proof, Windows test seams | **New platform-specific `ai/src/exec/windows.rs`** (SE2b.1) | Native mechanisms; no Unix analogue should be emulated. |
| Git Bash/PowerShell 7 resolution, command-line quoting, environment block construction/sorting, transport limits, executable/cwd checks, exit-code/encoding semantics | **New platform-specific `ai/src/exec/windows_shell.rs`** (SE2b.2) | Depends on Windows shell installations/paths/encoding and host environment policy; explicitly out of scope for SE2b.1. |
| Windows `ShellExecutor` integration (registry/reservation use, collector, mailboxes, stream report, Session/barrier tests) | **New `WindowsShellExecutor` + shared runner integration** in SE2b.3 | Does not belong in SE2b.1; no production host enablement in any of these slices. |

**Slice boundary confirmation:**
- **SE2b.1:** `custody.rs` extraction preserving Unix, neutral drain types, `windows.rs` supervision/ownership/reclaimable reader, Windows unit/integration tests, dependency features. No shell resolution, command transport, Git Bash/PowerShell invocation, collector wiring, Session executor attachment or host enablement.
- **SE2b.2:** `windows_shell.rs` resolution (native Git Bash verified/excludes WSL paths; PowerShell 7), environment block policy and command transport/limits/encoding. Builds `WindowsProcessSpec` values for SE2b.1.
- **SE2b.3:** `WindowsShellExecutor` implementing `ShellExecutor`, collector/mailbox integration (shared extraction), Session/custody/collector tests. Still no production host enablement unless separately authorized.

---

## 7. Proposed file-level implementation plan (SE2b.1)

1. **`ai/Cargo.toml` (Windows target dependency):** add the three named `windows-sys` features; decide/add the optional ToolHelp test feature per §3.1. No new crate.
2. **`ai/src/exec/custody.rs` (new, platform-neutral):**
   - Move/refactor registry `EntryState`, `RegistryMap`, `ReclaimMsg`/pending/abandon bookkeeping, reservation/deposit/quarantine logic, phase/report publication, eviction, acknowledgment, shutdown, and reclaimer loop behind `CustodyBackend`/`Lease`.
   - Preserve exact SE2-H1 semantics: `releases_barrier`-gated `acknowledge`, producer completion never sets holder observation, `settled` idempotence, pre-spawn backpressure at `2 * capacity`, atomic admission closure, permanent retention limitation, no hidden Drop cleanup, reclaimer thread lifetime/ownership.
   - Keep `test_seams` behavior for registry startup/transfer/reclaimer panic either generic or delegated so existing `se2a3_unix` tests remain unchanged.
3. **`ai/src/exec/mod.rs`:** declare `custody` and `#[cfg(windows)] pub mod windows;`; move/re-export neutral `DrainReport`/`DrainStop` (or add a neutral `supervision` module and re-export from `unix`); no change to public contract shapes.
4. **`ai/src/exec/unix.rs`:** adapt to generic registry backend and neutral drain types; retain all Unix process code, module docs, public functions/constants and public re-exports expected by existing tests. Do not change Unix cleanup/semantics beyond mechanical delegation; run the full accepted Unix test set as a regression gate.
5. **`ai/src/exec/windows.rs` (new):**
   - Handle RAII wrappers (`WinHandle` with explicit `close`/inert/optional ownership); spawn guard and attribute-list guard.
   - `WindowsProcessSpec`/pre-spawn validation; job creation/limit; pipe pair creation (named output + stdin); explicit handle list + `STARTUPINFOEXW`; `CreateProcessW` suspended; parent endpoint closure; assignment; cancellation safepoints; `ResumeThread` decision; supervision loop; overlapped reader state machine; final drain; Windows cleanup/proof; `WindowsBackend` lease and `execute_process*`; panic `catch_unwind`/deposit; test seams.
   - Module docs pin bounds: `SUPERVISOR_POLL_SLICE=10ms`, `KILL_SETTLE_BOUND=500ms`, `FINAL_DRAIN_BOUND=100ms`, `FINAL_DRAIN_MAX_BYTES=1MiB`, `OUTPUT_READ_CHUNK=8KiB`, `READ_CHUNKS_PER_TURN=16` (same values as Unix; no Windows grace phase; document no `TERM_GRACE`).
   - Record terminal precedence and proof obligations in module docs in the style of `unix.rs`.
6. **`ai/tests/se2b1_windows.rs` / `ai/tests/se2b1_windows_reclamation.rs` (new, `#[cfg(windows)]`):** deterministic native tests per §8, using `cmd.exe`/`ping`/`ping`-free helpers or a minimal test-only helper target; fault seams for hard-to-reach failures; no production host attachment.
7. **CI workflow:** existing `scope=full` Windows job runs `cargo test --all` under `ai`, so new Windows tests are included automatically. If focused iteration is desired, add a scoped Windows lane only if required; milestone acceptance still requires `scope=full` at the exact implementation revision and `unix-dev`/full Unix regressions remain green. No workflow weakening.
8. **SE2b.2/3 follow-ups (not in SE2b.1):** `ai/src/exec/windows_shell.rs` and shared executor runner/progress extraction; collector/mailbox/Session integration; corresponding tests.

---

## 8. Deterministic test matrix and validation design

### 8.1 Fault seams (test-only, inert in production)

Place in `windows::test_seams` with names documented at use site, following the Unix pattern: `FAIL_JOB_CREATE`, `FAIL_SET_LIMITS`, `FAIL_PIPE_CREATE`, `FAIL_UPDATE_ATTRIBUTE`, `FAIL_ASSIGN_PROCESS`, `FAIL_RESUME_THREAD`, `FAIL_TERMINATE_JOB`, `FAIL_TERMINATE_PROCESS`, `FAIL_QUERY_JOB`, `FAIL_CANCEL_IO`, `FAIL_EVENT_WAIT`, `PANIC_AFTER_SUSPENDED_CREATE`, `PANIC_AFTER_ASSIGN`, `PANIC_IN_SUPERVISOR`, `PANIC_IN_RECLAIM_ATTEMPT`, `PANIC_IN_FINAL_DRAIN`, `FAIL_LEASE_TRANSFER`, plus counters for published progress snapshots when SE2b.3 arrives. Each seam simulates exactly one hard-to-reach failure and must state what it simulates; real OS staging is preferred where deterministic.

### 8.2 Test matrix

| Requirement | Unit tests / fault seams | Native Windows integration tests | GitHub Actions | Jo's hands-on / external evidence |
|---|---|---|---|---|
| No user-code execution before containment | Seams `FAIL_ASSIGN_PROCESS`, cancellation pre-resume, `PANIC_AFTER_SUSPENDED_CREATE`; marker command not run | Real assignment failure: target job with `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` limit 1 occupied by suspended dummy; `AssignProcessToJobObject` fails `ERROR_NOT_ENOUGH_QUOTA`; marker file/output absent; suspended ID reaped by explicit abort **[P]** | Full Windows job runs these tests on `windows-latest` | Jo confirms no marker/history output when assignment/resume fails |
| Assignment and resume failures | Seams verify `SpawnFailed`, cleanup status, no resume call, handle counts baseline; `ResumeThread` return -1/>1/0 mapping | Real active-limit assignment failure (above); invalid/missing application/cwd pre-spawn; helper marker child never resumed | Windows full matrix | Inspect task/history classification (`SpawnFailed` only for proven non-execution) |
| Child and grandchild cleanup on normal exit, cancellation, timeout | Seam/fake timeouts; cleanup helper asserts termination before `Complete`; stream report | Leader spawns child and grandchild (`cmd.exe` + `ping` or test helper); record PIDs; normal leader exits with living grandchild, cancel and timeout while both run; after return assert both `WaitForSingleObject` signaled/exit codes and job count zero; no leftover process | Windows full matrix (repeatable timing bounds, no brittle exact ms assertions) | Jo runs real Git Bash/PowerShell commands with background descendants in SE2b.2/3; verifies Task Manager/Process Explorer empty |
| Nested Job Object restrictions | `FAIL_ASSIGN_PROCESS` for incompatibility; assert no uncontained fallback | Helper runs inside a staging parent job (including parent UI restriction/limit cases, and current host job where present **[P]**); normal nested execution succeeds and child job termination clears parent accounting; incompatible staged case fails closed with `SpawnFailed`; verify no `CREATE_BREAKAWAY_FROM_JOB` escape from our job | Windows runner; note runner job hierarchy is real nested evidence | Jo tests under real Windows Terminal/IDE/agent job environments and reports behavior |
| Inherited handle isolation | Unit test verifies handle list contains only stdin-read/output-write and all other handles non-inheritable; fault seam for attribute update failure | Parent creates unrelated inheritable event/pipe not in list; helper child attempts to use its numeric handle and must fail (`ERROR_INVALID_HANDLE`/no event signal); verify job/process/thread handles absent in child; verify stdout/stderr merge works and stdin EOF observed | Windows full matrix | Jo observes no inherited handles in normal host usage (Process Explorer optional) |
| Descendant-held output pipes | Direct `OutputReader` unit tests with externally held writer: pending read, cap, deadline, cancel, EOF; check lower-bound counters and no silent drop | Leader exits while descendant holds stdout pipe; job cleanup kills descendant and final drain reaches EOF; separate explicit writer-outside-job test through reader seam/extra writer handle asserts bounded return and `unobserved_remaining_possible`/incomplete capture with cleanup independent | Windows full matrix | Jo runs long-output/background-duplication command and confirms bounded prompt return with honest truncation |
| Bounded reader termination | Overlapped unit tests: pending read cancel succeeds (`ERROR_OPERATION_ABORTED`); cancel race with data counts bytes; `FAIL_CANCEL_IO`/`FAIL_EVENT_WAIT` retains reader and never closes pending handle; elapsed time bounded; `OutputReader` panic backstop safely leaks only unconfirmed pending state | Execute command with open writer and no EOF, cancel/timeout; assert return bounded, no reader thread exists, handles after settle baseline; repeated cancel trials | Windows full matrix | Jo verifies cancel/timeout responsiveness with output flood and held pipe |
| Repeated execution without handle or thread leaks | `GetProcessHandleCount` baseline warm-up; optional `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)` thread count; registry reclaimer shared thread accounted | 50–100 sequential runs across success/timeout/cancel/descendant/reader-held paths; after drain assert handle count/thread count return to baseline (±registry reclaimer thread) and no leftover process PIDs | Windows full matrix (run serially where global handle/thread counts are asserted) | Jo runs repeated commands and observes system process/handle stability; long soak if required |
| Honest unresolved-custody reporting | Seams `FAIL_TERMINATE_JOB`/`FAIL_QUERY_JOB`/`FAIL_CANCEL_IO`: report `CleanupStatus::Failed`, phase `Unresolved`/`OwnershipLost`, `resources_not_reclaimed`, `leader_exit_known`, `live_members` truthful, token/barrier held; shutdown `Outstanding`; abandonment records `Abandoned` not `Reclaimed` | Stage a cleanup-resistant/query-failure state via seams; check Session barrier (SE2b.3) stays held, `custody_status`/`outstanding_custody` visible after facade drop, shutdown does not report `Drained`; explicit abandon releases only after record | Windows full matrix; full Linux/macOS regression for shared registry extraction | Jo verifies host UI/records distinguish failure/abandonment from success; no fake `Reclaimed` |
| Stream accounting and completeness | Direct DrainReport tests: clean EOF, cap, deadline, read error, cancel-race bytes; `complete` true only clean EOF; `capture_failed` not erased by taking diagnostic | End-to-end `execute_process_full` checks merged stdout+stderr ordering observation, UTF-8 replacement belongs collector (SE2b.3), EOF/cap/deadline/read-error reports | Windows full matrix | Jo reviews truncated/failed output presentation (SE3/4) |
| Panic and ownership-transfer safety | Seams panic after suspended create/assign/supervisor/reclaimer/final drain/lease transfer; assert panic unwinds, no resume after pre-resume panic, lease quarantined/queryable, no hidden second cleanup, no untracked thread | Panicking output consumer with descendant process; verify cleanup and original panic; repeated panics with handle count baseline | Windows full matrix | Review code/behavior; Jo observes no orphaned commands after tool failure |
| Timeout/cancellation race boundaries | Unit seams set cancel/deadline at loop boundaries; assert pinned precedence (leader exit > cancel > timeout; pre-resume cancel never runs) | Silent long-running command timeout, silent cancellation, rapid cancel/timeout near resume; elapsed duration bounded, outcome and cleanup independent | Windows full matrix | Jo verifies behavior on real machine scheduling |
| Regression preservation of accepted Unix/shared contract | Existing `--lib`, `se1_shell_*`, `se2a1_unix*`, `se2a2_unix`, `se2a3_unix` (51 tests) must remain green after registry extraction | N/A (Unix) | `scope=unix-dev` during iteration; `scope=full` at exact final revision | Independent review by Codex/Hana as required |

### 8.3 What can be proven where

- **Unit/deterministic seams:** phase/ordering logic, proof predicates, cancellation races, error mapping, failure classification, stream accounting, panic/deposit/quarantine handling, no hidden Drop/thread. These can force failures that cannot be induced reliably with real OS scheduling.
- **Native Windows integration tests:** actual OS kernel behavior on Windows 10/11/Server CI: suspended creation/no pre-assignment execution, real `AssignProcessToJobObject` failure with active-process limit **[P]**, nested job hierarchy, descendants/grandchildren, handle-list inheritance isolation, overlapped pipe cancellation/EOF, handle/thread counts, real cleanup proof.
- **GitHub Actions `windows-latest`:** regression evidence across a clean Windows runner and its host job hierarchy; full `scope=full` at the exact implementation revision is milestone acceptance. Intermediate Unix corrections use `scope=unix-dev`; no Windows acceptance is claimed from a queued/cancelled run. A dedicated Windows development lane is optional; if added, full scope remains unchanged.
- **Jo's hands-on verification:** real user Windows machine installs/hosts, desktop/console/no-popup behavior, real Git Bash and PowerShell 7 installations/transport (SE2b.2), IDE/Windows Terminal/agent nested-job environments, interactive cancellation/session close/shutdown, sustained repeated use, and SE2b.2 transport limits/encoding. These are not provable in GitHub Actions alone.

---

## 9. Unresolved questions and implementation blockers

1. **Exit-code representation (needs ruling before SE2b.3, not a SE2b.1 blocker).** Windows process exit codes are 32-bit `u32`; the accepted shared contract has `ExecOutcome::Exited(i32)`. Normal shell codes 0–255 fit, but high-bit codes (e.g. NTSTATUS values) do not. Proposed: preserve the bit pattern with a documented `u32 as i32` mapping and recover with `as u32` rather than truncating/normalising; changing the shared enum shape would be a contract change and must not be improvised. SE2b.1 can keep internal exit codes as `u32` and map at the integration boundary.
2. **`CleanupStatus::SurvivorsPossible` on Windows.** Should a confirmed-empty owned job report `Complete` (recommended, matching accepted Unix behavior where `SurvivorsPossible` is never emitted after group settlement) while documenting that `Win32_Process.Create`/broker-launched processes and processes explicitly allowed to break away by an external parent job are outside owned custody? Confirm this wording/semantics before host enablement.
3. **`ActiveProcesses` proof nuance across Windows versions.** Microsoft documents that `ActiveProcesses` decrements when the terminated process exits and all references are released; our probe observed immediate decrement after `TerminateJobObject` even with `hProcess` open. The implementation should require both leader-handle signaled/exit-code success and `ActiveProcesses == 0` (treating disagreement as unresolved) and verify this on CI/Jo's Windows versions. No blocker if the conservative two-condition proof is used.
4. **Generic custody registry extraction scope.** Recommended to extract the state machine before Windows uses it, preserving all Unix tests/public paths. If independent review considers touching `unix.rs` in SE2b.1 too broad, the alternative is to land the extraction as a preparatory commit in SE2b.1 before `windows.rs` and gate on the full Unix matrix; duplicating the registry is not recommended.
5. **Reader cancellation-failure retention policy.** When `CancelIoEx`/completion wait cannot confirm within the bound, the design retains/leaks the stable pending allocation and handle rather than freeing memory or closing a pending handle; a host may eventually record `Abandoned`. Confirm this permanent-retention/leak policy is acceptable (it mirrors the accepted Unix permanent-retention limitation). No bounded-safe alternative exists without risking use-after-free or closing pending I/O.
6. **Nested Job minimum supported Windows version.** Nested jobs are documented from Windows 8/Server 2012; older Windows hosts may fail assignment when already in a job. The design fails closed on assignment failure and does not claim support for older versions. Confirm the official supported baseline (recommend Windows 10/11 + supported Server; CI `windows-latest`) and whether a preflight OS-version refusal is wanted.
7. **Named-pipe name/security posture.** The pipe is local, single-instance, `PIPE_REJECT_REMOTE_CLIENTS`, created with a default security descriptor; it carries output only, after child creation. A same-account local process can potentially interfere with a predictable pipe name (outside V1's same-account threat model). Confirm this is acceptable; use a unique PID+counter+monotonic/entropy name with `FILE_FLAG_FIRST_PIPE_INSTANCE` and bounded retry. No secret or command text travels through the pipe before process start.
8. **Optional test feature `Win32_System_Diagnostics_ToolHelp`.** Confirm allowing this additional feature on the existing `windows-sys` dependency (no new crate) for OS thread-count reclamation proof, or choose the weaker test-counter alternative.
9. **Console/window creation flags.** SE2b.1 uses no `CREATE_NO_WINDOW`/console flags; hidden-console/no-popup behavior for Git Bash/PowerShell 7 is a transport/host concern for SE2b.2/3. Confirm if any creation flags must be pinned earlier (do not silently add host policy to supervision).
10. **Graceful termination.** Windows has no accepted TERM analogue in the current contract; design uses immediate `TerminateJobObject` followed by bounded settlement. Confirming no graceful Windows phase is required for V1. If later required, it needs a separate design (console control events are not reliable for non-interactive/background shells).
11. **Local probe limitations.** Probes ran on one Windows 11 x64 host (`10.0.26300.10251`) under an existing host job; nested-job/CI-runner and Server behavior must be confirmed in the Windows CI matrix. Jo's hands-on verification remains pending (no production host yet).

**Explicit blockers for SE2b.1 implementation:** none of the above prevents starting the SE2b.1 supervision foundation if the reviewer accepts the recommended defaults; items 1–2 must be ruled on before SE2b.3 integration, and items 3–5 should be confirmed as design assumptions before implementation.

---

## 10. References

### 10.1 Authoritative specification and repository records (inspected)

- `C:\Users\ncode\Downloads\SE0-FINAL-AMENDED-SPECIFICATION.md` — A3 contract, A7 lifecycle/output, A9 worker/reader reclamation, A11 dependencies/slices, Part B SE1 contexts.
- `C:\Users\ncode\Downloads\SE2A3-IMPLEMENTATION-SPEC.md` — Unix integration scope, ownership invariants, barrier/shutdown/collector semantics, host gates.
- `C:\Users\ncode\Downloads\SE2A3-C2-E1-EVALUATION-HANA\SE2A3-C2-E1-EVALUATION-HANA.md` — acceptance verdict and §6 latent items; SE2b.1 readiness statement.
- `tasks/archive/docs-se2a-integration-obligations-1218-1508.md` — obligations 1–11 and updates.
- `tasks/archive/fix-se2a3-c2-corrections-1220-0043.md` — N1–N4/P1–P7 closures and host-gate wording.
- `tasks/archive/fix-se2h1-custody-hardening-1220-0152.md` — settled idempotence and phase-gated acknowledgment hardening.

### 10.2 Microsoft documentation consulted

- Job Objects overview: https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects
- Nested Jobs: https://learn.microsoft.com/en-us/windows/win32/procthread/nested-jobs
- `CreateJobObjectW`: https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-createjobobjectw
- `AssignProcessToJobObject`: https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-assignprocesstojobobject
- `SetInformationJobObject`: https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-setinformationjobobject
- `QueryInformationJobObject`: https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-queryinformationjobobject
- `TerminateJobObject`: https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-terminatejobobject
- `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION`: https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information
- `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`: https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_extended_limit_information
- `JOBOBJECT_BASIC_PROCESS_ID_LIST`: https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_process_id_list
- `CreateProcessW`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw
- Process Creation Flags (`CREATE_SUSPENDED`, `EXTENDED_STARTUPINFO_PRESENT`, `CREATE_UNICODE_ENVIRONMENT`): https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags
- `InitializeProcThreadAttributeList`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-initializeprocthreadattributelist
- `UpdateProcThreadAttribute` (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, `PROC_THREAD_ATTRIBUTE_JOB_LIST`): https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute
- `DeleteProcThreadAttributeList`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-deleteprocthreadattributelist
- `ResumeThread`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-resumethread
- `TerminateProcess`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-terminateprocess
- `GetExitCodeProcess`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getexitcodeprocess
- Inheritance: https://learn.microsoft.com/en-us/windows/win32/procthread/inheritance
- `SetHandleInformation`: https://learn.microsoft.com/en-us/windows/win32/api/handleapi/nf-handleapi-sethandleinformation
- `CloseHandle`: https://learn.microsoft.com/en-us/windows/win32/api/handleapi/nf-handleapi-closehandle
- `CreateNamedPipeW`: https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew
- Synchronous and Overlapped Pipe I/O: https://learn.microsoft.com/en-us/windows/win32/ipc/synchronous-and-overlapped-input-and-output
- Named Pipe Type, Read, and Wait Modes: https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-type-read-and-wait-modes
- `CreatePipe`: https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createpipe
- `PeekNamedPipe`: https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-peeknamedpipe
- `ReadFile`: https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-readfile
- Synchronous and Asynchronous I/O: https://learn.microsoft.com/en-us/windows/win32/fileio/synchronous-and-asynchronous-i-o
- `CancelIoEx`: https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex
- `CancelSynchronousIo`: https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelsynchronousio
- `GetOverlappedResult`: https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getoverlappedresult
- Windows-sys 0.61.2 bindings inspected locally at `C:\Users\ncode\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\windows-sys-0.61.2\src\Windows\Win32\System\{JobObjects,Pipes,IO,Threading}\mod.rs`.

### 10.3 Inspected source locations

- `ai/src/exec/mod.rs`: shared contract and types (`ExecutionId`/`DispatchId` ~48–86, `PreparedExecRequest` ~285, `ExecControl` ~361, `ExecOutcome` ~448, `CleanupFailure` ~509, `CleanupStatus` ~545, `ExecResult` ~577, `StreamCaptureReport` ~654, `CustodyId`/`CustodyPhase` ~676–750, `CustodyReport` ~751, `ShellExecutor` ~856, `ExecHandle` ~1457, `spawn_custody_joiner`/`CustodyWatch` ~1577–1898, env policy ~1007–1177).
- `ai/src/exec/unix.rs`: module bounds/limitations ~1–155, test seams ~168, `UnixProcessSpec` ~234, execution entry points ~289–368, `execute_process_inner` ~369, `settle_reservation` ~721, `OwnedProcess`/Drop ~777–976, `CustodyRegistry`/reserve/shutdown/abandon/acknowledge/transfer/quarantine ~1166–1800, reclaimer ~1853–2135, `OutputReader`/drain/final_drain ~2993–3140, cleanup algorithm ~3604+.
- `ai/src/exec/unix_shell.rs`: shell resolution/transport ~175–470, `ProgressMailboxGuard`/mailbox ~524, `UnixShellExecutor`/`ShellExecutor` impl ~555–730.
- `ai/src/exec/collector.rs`: `BoundedCollector` ~245, `push` ~370, `progress_snapshot` ~573, `finish_with_redactions` ~594.
- `ai/src/session.rs`: `UnconfirmedCustody` ~640, `refresh_custody_hold` ~1442, `execution_active` ~1516, `transfer_execution_to_custody` ~2020, `custody_status` ~2431, `outstanding_custody` ~2450, `shutdown_executor` ~2500, `abandon_custody` ~2531, `poll_execution_result` ~2672.
- `ai/Cargo.toml`: Windows target dependency and existing features.
- `ai/tests/se2a3_unix.rs`, `ai/tests/se2a1_unix.rs`, `ai/tests/se2a1_unix_reclamation.rs`: accepted regression patterns and coverage names.

### 10.4 Local research probes (outside production code)

Performed with a temporary standalone Rust crate at `C:\Users\ncode\AppData\Local\Temp\gev-se2b-probe` (not in the repository, not committed), using `windows-sys 0.61.2` on Windows 11 x64 build `10.0.26300.10251`, Rust `1.100.0` host `x86_64-pc-windows-msvc`:

| Probe | Observed result |
|---|---|
| Current process job membership | `IsProcessInJob(GetCurrentProcess(), NULL)` true (host job present). |
| Private job + kill-on-close | `CreateJobObjectW(NULL,NULL)` succeeded; query returned flags `0x2000` (`KILL_ON_JOB_CLOSE`); no process associated initially. |
| Suspended create → assign → resume | `CreateProcessW(CREATE_SUSPENDED)` + `AssignProcessToJobObject` + `ResumeThread` (previous count 1) exited 7; `GetExitCodeProcess=7`; job accounting `ActiveProcesses=0` after exit even before closing `hProcess`. |
| Leader exit with surviving descendant | `cmd /c "start /b ping ... & exit 3"` exited 3 while job `ActiveProcesses=1`; closing leader handle did not clear it; `TerminateJobObject` returned true and immediate query showed `ActiveProcesses=0`. |
| Running child + grandchild termination | Job `ActiveProcesses=2`; `TerminateJobObject` returned true; immediate query `ActiveProcesses=0`; leader exit code 124. |
| Nested jobs | Parent job + child job `KILL_ON_JOB_CLOSE` assignments both succeeded on this host; parent/child accounting tracked the same process; terminating child job cleared both parent and child counts to 0. Parent job UI restriction did not block assignment to a child job with no UI limits in this probe (this is not a general guarantee; implementation still fails closed on assignment failure). |
| Real assignment failure staging | Target job with `ACTIVE_PROCESS` limit 1 occupied by suspended dummy; assigning second suspended process failed `ERROR_NOT_ENOUGH_QUOTA` (1816); second process remained suspended (`WaitForSingleObject` timeout, exit code `STILL_ACTIVE 259`); marker command never ran; explicit `TerminateProcess` + wait cleaned it. |
| `CreatePipe` + `PeekNamedPipe` | Empty `Peek` returned success/0; write 5 bytes then `ReadFile(100)` returned 5 immediately with writer open; closing writer with empty pipe produced `ERROR_BROKEN_PIPE` (109) on `Peek`/`ReadFile`. Documentation caveat about synchronous-handle `PeekNamedPipe` blocking in multithreaded applications remains decisive. |
| Overlapped named pipe + synchronous client | Server `CreateNamedPipeW(PIPE_ACCESS_INBOUND|FILE_FLAG_OVERLAPPED|FILE_FLAG_FIRST_PIPE_INSTANCE)`, synchronous client `CreateFileW`; `ConnectNamedPipe` returned `FALSE`/`ERROR_PIPE_CONNECTED` (535); empty read returned `FALSE`/`ERROR_IO_PENDING` (997); synchronous client write completed 16 bytes; event wait + `GetOverlappedResult` returned success 16; immediate read with data returned success and `GetOverlappedResult` success 3; `CancelIoEx` on pending read returned true and completion returned `FALSE`/`ERROR_OPERATION_ABORTED` (995); closing client with pending read produced completion `FALSE`/`ERROR_BROKEN_PIPE` (109), n=0. |
| End-to-end handle list flow | Named-pipe output + stdin pipe + `STARTUPINFOEXW` handle list `[stdin_read, output_write]` + `STARTF_USESTDHANDLES` + `CREATE_SUSPENDED|EXTENDED_STARTUPINFO_PRESENT|CREATE_UNICODE_ENVIRONMENT`; close parent child-end copies; assign before resume; resume; output `hello-exact\r\n` received via overlapped reads; EOF `ERROR_BROKEN_PIPE`; exit 0; job `ActiveProcesses=0`. |

All probe source remains outside the repository; no production code was modified.
