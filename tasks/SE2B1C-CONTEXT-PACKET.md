# SE2b.1c Implementation Context Packet

## 1. Inspected revision and reference availability

Inspected 2026-12-20 21:31–21:41 +0800. Repository `C:\Users\ncode\scripts\gev`, branch `shell-execution`, clean tree, HEAD `70135c810ee4c3a6184da8c6283922ba031bc504` (`docs: archive SE2b.1b independent evaluations`). Accepted SE2b.1b `de517d7166d05bcec96ff0065d7e240a307854bb` and closeout `5430240` are ancestors of HEAD. Line numbers pinned to HEAD. No branch switch, edits, compilation, tests or experiments.

**Reference bundle:** `C:\Users\ncode\scripts\gev-docs\SE2b.1c-PREP` holds the five required reference docs, checksums match sources; citations below use bundle filenames. Hana copy from Downloads (repo archive absent).

| Reference | Bundle filename | Length |
|---|---|---|
| Implementation spec | `SE2B1-IMPLEMENTATION-SPEC.md` | 371 L |
| Design evaluation | `SE2B1-DESIGN-EVALUATION-CODEX.md` | 143 L |
| Settlement record | `fix-windows-settlement-1220-1935.md` | 294 L |
| Backend panic-safety record | `fix-backend-hook-panic-safety-1220-1236.md` | 327 L |
| Hana 1b final evaluation | `SE2B1B-F-E1-EVALUATION-HANA.md` | 76 L |
| Archived probe dirs | `tasks/archive/SE2B1B-E1-probes/`, `SE2B1B-C1-E1-probes/`, `SE2B1B-C1-R2-E1-probes/`, present | |
| Design probe crate (d1e1) | `C:\Users\ncode\AppData\Local\Temp\gev-d1e1-0238`, present: `src/main.rs` 59 L, `src/bin/tree.rs` 35 L, `src/bin/stdspawn.rs` 51 L, `prompt.md`; no raw output log found |
| Pi exploratory probe | `C:\Users\ncode\AppData\Local\Temp\gev-se2b-probe`, present: `src/main.rs` 471 L; no raw output log found |

## 2. Applicable requirements

Source line ranges are authoritative; requirements not reinterpreted.

### Belongs to SE2b.1c

- **Pre-creation ownership.** `SE2B1-IMPLEMENTATION-SPEC.md` §1.1 L29–36: prepare job/pipe resources before launch; no endpoint close or fallible/unwinding action between successful creation and committed ownership. §2 L329–330 forbids implementing later slices early; §2 1c L351–355 defines 1c scope.
- **Restricted inheritance (our spawn).** Spec §1.5 L166–175; `SE2B1-DESIGN-EVALUATION-CODEX.md` H1 L81. Exactly two distinct inheritable handles: child stdin read and common stdout/stderr write; stable aligned attribute storage; close parent child-end copies on all paths and stdin writer before resume; EOF requires closing every writer, not parent stdin read copy; keep job, event, process, thread and **output server** handles non-inheritable.
- **Named-pipe creation, connection, identity.** Spec §1.6 L191–215; design eval H2 L83–89. Fresh unpredictable non-secret-derived names; `FILE_FLAG_FIRST_PIPE_INSTANCE`; local-only `PIPE_REJECT_REMOTE_CLIENTS`; single inbound instance; byte/wait modes; overlapped server and synchronous child writer; explicit least-privilege DACL for intended logon/security context and restricted-token testing; reject remote clients. Check server/client against `INVALID_HANDLE_VALUE`; never open client after failed first-instance creation; keep sole server open; require our client open and verify both endpoint PIDs against current process before inheritance. On collision/stolen connection/mismatch/indeterminate pairing, discard safely and fail closed or retry a fresh name within a small bound; never reconnect to a stranger, wait indefinitely or retry the command. Prefer immediate client connection and omit redundant `ConnectNamedPipe`; if retained, give it its own stable `OVERLAPPED`/event. `ERROR_PIPE_CONNECTED` is not peer identity; `ERROR_IO_PENDING` creates pre-spawn custody that must be settled or retained even on cancellation.
- **Stable overlapped operation/state machine.** Spec §1.7 L217–255; design eval R1 L58–69, R2 L71. Own reader inside lease before issue; preallocate stable operation storage (e.g. pinned non-`Unpin` storage with interior mutability/raw FFI pointers) with zeroed `OVERLAPPED`, fixed buffer, server handle and manual-reset event; move only owning indirection; no borrow/reborrow/buffer access/resize/reuse/event reset/close in flight; document unsafe `Send` proof for unique cross-thread ownership; keep callbacks/borrowed sinks/collector references outside transferable lease. Set issuing state before FFI, publish actual result without unwind gap; one operation at a time; reset event/initialize fields only when idle; capture errors immediately; same discipline for connect if used. Transitions (L239–255): `ReadFile` true -> synchronous completion, nonwaiting `GetOverlappedResult` actual count, consume once; false + `ERROR_IO_PENDING` -> bounded event wait also monitoring leader, reap `wait=false`, `IO_INCOMPLETE` stays pending, failed wait/invalid observation/timeout cannot authorize free; successful count zero (possible after zero-length write) -> reissue subject to fairness/deadlines, never EOF; `ERROR_BROKEN_PIPE` on established byte stream -> clean end after earlier data if no prior capture failure/truncating stop, `NO_DATA` alone conservatively incomplete; cancel result (success, `ERROR_NOT_FOUND`, other) still requires checking original operation, reaping normal bytes once, expected `ERROR_OPERATION_ABORTED` as intentional stop, or definitive I/O error as capture failure; distinguish failed observation from completed error; unexpected abort is not EOF; unknown completion -> retain entire operation/event/pipe, retry observation/cancellation in custody, no new reads/close to force progress.
- **Outer ownership/panic safety.** Spec §1.7 L249–255; design eval R2 L71. No Drop cancellation/wait/leak backstop; keep outer owner across supervisor, consumer, drain, emergency handling and transfer; publish idle/completed before consumer; catch consumer panic, disable consumer, run bounded cleanup with discarding sink, preserve original panic and deposit on interrupted settlement; Drop may only deposit into prearranged owner or close proven-idle resources; quarantine retains actual lease; only after explicit recorded abandonment with terminal I/O unobservable may the whole allocation/handles be retained for process lifetime, documented and not routine panic recovery.
- **Reader-specific settlement evidence.** Spec §1.8 L257–270; design eval R3 L73. Process and reader are independent proofs with one publication; process-only retry must not reissue reads; reader-only retry must not reuse closed job handles, signal anything or invoke old consumer; lost process identity cannot justify dropping pending I/O; settle safe components independently or quarantine residual. With zero job members and pending I/O, publish reader-specific `CleanupStatus::Failed`, custody token, outstanding barrier and truthful zero count; held external writer with settled cancellation may give incomplete capture while permitting complete cleanup; freeze delivered result; late bytes belong to custody disposal, never retroactive output.
- **Bounded drain/capture accounting.** Spec §1.9 L272–297; design eval R4 L75. Bounds: poll slice 10 ms; per-turn read budget 16 × 8 KiB including zero-progress completions; termination settlement 500 ms; final drain 100 ms/1 MiB; dedicated cancel/reap at most 100 ms after drain. Absolute cutoffs, clamp inner waits to remaining outer budget, never restart on error/readiness, never spin on already signaled leader during drain, check time/control during floods, bounded nonblocking consumers, measure full elapsed. Keep `capture_failed` sticky; limit delivery by cap/time; account late observed bytes as discarded; mark totals lower bounds; deadline/cap never becomes complete capture on later EOF; preserve accepted `DrainReport` semantics (`ai/src/exec/unix.rs` L1935–1974).
- **Ownership primitives and terminal retention.** Spec §1.10 L321–323: ownership primitives must not add hidden Drop disposal bypassing accounting. Full SE2b-R1 accounting is deferred to 1e (§1.10 L324–325; §2 L364–371). Accepted backend hook behavior: `ai/src/exec/custody.rs` L1–115; `fix-backend-hook-panic-safety-1220-1236.md` L73–104.

### Deferred to 1d, 1e or host enablement

- **1d:** spec §2 L357–362 — combined process/reader supervisor loop, exact terminal precedence, independent settlement publication, pinned bounded observation/cleanup/drain policies, neutral drain-accounting sharing, combined failure/panic/transfer seams.
- **1e:** spec §2 L364–371, §1.10 L299–325 — connect real Windows process/reader lease through accepted custody backend/registered execution path (reservation, observe/attempt/proof, transfer, quarantine, abandonment, reclaimer, shutdown), implement SE2b-R1 accounting, prove repeated mixed-path resource baseline stability. Also `fix-windows-settlement-1220-1935.md` L28–30.
- **Host enablement:** spec §1.5 L177–189 — reverse-inheritance protection across all host launchers; shell transport, Session integration and host enablement outside slices (spec L12–15). `SE2B1B-F-E1-EVALUATION-HANA.md` L69–74 repeats deferred enablement obligations.

## 3. Source navigation map

| Path | Symbol / region | Lines | Relevance / dependency |
|---|---|---|---|
| `ai/src/exec/windows.rs` | Module contract | 1–68 | Ownership model; no named-pipe/overlapped reader yet. |
| `ai/src/exec/windows.rs` | `HandleFailureSentinel`, `HandleAcquireError`, `HandleCloseError`, `HandleCloseOutcome`, `HandleCloseState`, `HandleIdentityProbe` | 104–185 | Failure sentinels and non-retry close evidence; reusable for pipe/event handles. |
| `ai/src/exec/windows.rs` | `test_seams` | 190–765 | Process seams/captured spawn/close protection; no reader seams. |
| `ai/src/exec/windows.rs` | `test_fixture_support` | 767–863 | Worker/supervisor accounting and fixture teardown. |
| `ai/src/exec/windows.rs` | `close_handle_once`, `OwnedHandle`, `SettlementHandle`, close helpers | 865–1159 | Disposable vs settlement-required ownership, exactly-once close, identity loss. |
| `ai/src/exec/windows.rs` | `SUPERVISOR_POLL_SLICE`, `TERMINATION_SETTLEMENT_BOUND`, assignment/resume state | 1160–1223 | Existing timing constants and terminal state model. |
| `ai/src/exec/windows.rs` | `WindowsChildStdio` | 1224–1312 | Caller child stdio ownership, inheritance flagging, disposal; 1c pipe handles integrate here. |
| `ai/src/exec/windows.rs` | `PrelaunchSetup`, `finish_prelaunch_run` | 1315–1538 | Pre-creation setup ownership across failure/unwind; residual deposit. |
| `ai/src/exec/windows.rs` | `WindowsLease` (`observe` 1818) | 1540–1852 | Residual lease for backend; reader must be owned here. |
| `ai/src/exec/windows.rs` | `WindowsBackend` | 1853–1895 | Backend hooks for Windows lease; process/job only. |
| `ai/src/exec/windows.rs` | `WindowsOwnershipRegistry` | 1896–1980 | Durable registry, reservation, dispatch lookup, reclamation. |
| `ai/src/exec/windows.rs` | `PreCreationOwnership` | 1981–2079 | Armed output slot/accountable deposit transfer before launch. |
| `ai/src/exec/windows.rs` | `AcquisitionState`, `AcquisitionGuard`, `ArmedProcessOutputSlot`, `PublishedProcess` | 2080–2510 | Post-success publication and panic-safe deposit boundaries. |
| `ai/src/exec/windows.rs` | `WindowsProcessSpec`, `WindowsProcessRun` | 2512–2535 | Caller one-shot input/stdio slot and result evidence. |
| `ai/src/exec/windows.rs` | `ProcThreadAttributeList` | 2585–2674 | Stable aligned attribute storage and restricted inheritance list. |
| `ai/src/exec/windows.rs` | `install_private_job`, `configure_private_job`, `create_private_job` | 2675–2736 | Corrected job factory ownership; pipe setup follows same pattern. |
| `ai/src/exec/windows.rs` | Job/process observation/termination helpers | 2737–2949 | Bounded wait/query/terminate primitives/error classification. |
| `ai/src/exec/windows.rs` | `cleanup_windows_lease`, `inline_cleanup`, `cleanup_and_finalize_windows_lease` | 2950–3323 | Unified cleanup/proof path for backend attempt; reader settlement attaches here. |
| `ai/src/exec/windows.rs` | `supervise_running_leader`, `supervise_published_process`, emergency cleanup | 3324–3638 | Current process loop/unwind; combined loop deferred to 1d. |
| `ai/src/exec/windows.rs` | `execute_process` | 3639–3954 | Entry point: validation, setup, reservation, arming, creation, supervision. |
| `ai/src/exec/windows.rs` | Tests | 3955–7612 | Helper exe, fixtures, native process tests; no reader coverage. |
| `ai/src/exec/custody.rs` | Module contract | 1–115 | Custody/backend ownership, panic, terminal-retention rules. |
| `ai/src/exec/custody.rs` | `BackendDisposition`, `BackendAttempt`, `BackendObservedState`, `BackendObservation` | 182–294 | Backend facts; `observe` must be nonblocking/side-effect-free. |
| `ai/src/exec/custody.rs` | `CustodyBackend`, `LeaseOwner`, `TerminalRetention` | 296–453 | Borrowed hooks and continuous lease ownership across hook panic. |
| `ai/src/exec/custody.rs` | `CustodyRegistry` (`reserve` 844, status/abandon/shutdown) | 735–1250 | Reservation, reports, abandonment, shutdown, reclaimer boundary. |
| `ai/src/exec/custody.rs` | `CustodyReservation` (`deposit_handle`, `mark_post_fork`, `begin_cleanup_attempt`, `cancel_no_spawn`, `fail_unwound_without_lease`, `settle`) | 1252–1649 | Deposit/attempt accounting and settle publication. |
| `ai/src/exec/custody.rs` | `CustodyDeposit::on_owned_drop`, reclaimer functions | 1651–2227 | Unwind deposit and reclaimer/abandonment sequencing. |
| `ai/src/exec/mod.rs` | `OutputLimits`, `OutputExcerpt`, `ExecControl`, `OutputSnapshot`, `ExecutionSink` | 119–448 | Collector bounds, cancellation, progress sink contract. |
| `ai/src/exec/mod.rs` | `CleanupFailure`, `CleanupStatus`, `ExecResult`, `StreamStop`, `StreamCaptureReport` | 499–668 | Public cleanup/stream reporting; reader failure uses existing fields. |
| `ai/src/exec/mod.rs` | `CustodyPhase`, `CustodyReport`, `ShellExecutor` | 682–958 | Custody evidence and executor obligations (reader stopped/joined). |
| `ai/src/exec/unix.rs` | Reader constants, `DrainStop`, `DrainReport`, `OutputReader`, `read_once`, poll helpers | 140–157, 1922–2199 | Accepted reader/drain semantics; `drain_bounded` 1995, `final_drain` 2023. |
| `ai/src/exec/unix.rs` | `cleanup_owned_with_budget` and drain call sites | 578–618, 2573–3049 | Unix cleanup/final-drain interaction; not Windows evidence. |
| `ai/src/exec/collector.rs` | `BoundedCollector`, `collect`, `collect_with_redaction` | 244–656 | Bounded output/redaction collection; `push` 370, `progress_snapshot` 573, `finish` 588. |
| `ai/Cargo.toml` | Windows dependency | 73–81 | Pinned `windows-sys = "=0.61.2"` features; no `Win32_System_IO` currently. |

## 4. Relevant structural outlines

`rrg` is available at `C:\Users\ncode\AppData\Local\gev\bin\rrg`; inspected its `--help`; used `rrg -d 1 <file>` and `rrg -d 2 ai/src/exec/windows.rs`. Condensed outlines preserving names/lines:

```text
ai/src/exec/windows.rs (top-level)
  test_seams 187-761; test_fixture_support 767-...; OwnedHandle 895-1079
  SettlementHandle 1080-1117; constants/state 1160-1223; WindowsChildStdio 1224-1312
  PrelaunchSetup 1332-1504; WindowsLease 1540-1852; WindowsBackend 1853-1895
  WindowsOwnershipRegistry 1896-1980; PreCreationOwnership 1981-2079
  AcquisitionGuard 2118-2347; ArmedProcessOutputSlot 2348-2434; PublishedProcess 2435-2510
  WindowsProcessSpec 2512-2535; ProcThreadAttributeList 2585-2674
  cleanup/observe helpers 2675-2949; cleanup_windows_lease 2950-3292
  inline/finalize 3293-3323; supervise_running_leader 3324-3407
  supervise_published_process 3416-3596; emergency cleanup 3597-3638
  execute_process 3639-3954; tests 3955-7612
ai/src/exec/custody.rs
  backend types 182-351; LeaseOwner/TerminalRetention 380-453
  CustodyRegistry 735-1250; CustodyReservation 1252-1649; CustodyDeposit 1651-1665
  reclaimer_main 1674-1965; reclaim_attempt 1986-2088; reclaim_abandon 2090-2227
ai/src/exec/unix.rs
  reader constants 140-157; DrainStop/DrainReport 1922-1974; OutputReader 1976-2121
  read_once 2123-2148; poll helpers 2150-2199; tests 3051-3928
ai/src/exec/collector.rs
  BoundedCollector 244-637; tests 658-1194
```

## 5. Existing interface contracts

- **Native handle ownership.** `OwnedHandle` constructors, `raw`, `try_close_in_place`, `close`, `forget_without_close` (`windows.rs` L895–1079); `SettlementHandle::from_owned_handle`, `close_after_terminal_transition` (L1080–1117); six `HandleCloseOutcome` variants (L134–168). `Drop` performs no close; rejected/ambiguous/interrupted closes retain identity evidence.
- **Caller-owned setup.** `WindowsChildStdio { stdin: OwnedHandle, stdout: OwnedHandle }` with `new`, `make_inheritable`, `dispose_in_place`, `into_parts` (L1224–1312); `WindowsProcessSpec.stdio: Option<WindowsChildStdio>` one-shot slot (L2512–2526); `PrelaunchSetup::new(&mut Option<WindowsChildStdio>)` (L1332–1504); `execute_process(&WindowsOwnershipRegistry, DispatchId, &mut WindowsProcessSpec, ExecControl) -> WindowsProcessRun` (L3639–3650).
- **Windows process lease.** `WindowsLease` owns job/process `SettlementHandle`s, thread/child stdio `OwnedHandle`s, assignment/resume states, leader exit/proof/loss/setup-error flags (L1540–1560); `observe(&self) -> BackendObservation` (L1818–1852). No reader/pipe/event/overlapped fields yet.
- **Custody backend leases/borrowed hooks.** `trait CustodyBackend: Send + Sync + 'static` with `type Lease: Send + 'static`; `attempt(&self, &mut Lease, Duration) -> BackendAttempt`, `observe(&self, &Lease) -> BackendObservation`, `disarm_drop(&self, &mut Lease)`, `release_reclaimed`, `release_ownership_lost`, `dispose_abandoned` (all `&mut Lease`) (`custody.rs` L296–351). `LeaseOwner` never implicitly drops an unresolved lease (L380–428); `TerminalRetention` stores id/lease/operation/panic (L430–453).
- **Cleanup disposition/observation.** `BackendDisposition::{Reclaimed,Unresolved,OwnershipLost,Quarantined}`, `BackendAttempt`/`BackendObservation` with truthful `leader_exit_known`/`live_members`/residual fields (`custody.rs` L182–294); `CleanupStatus::{Complete,SurvivorsPossible,Failed(CleanupFailure)}` and attempt/resource rules (`mod.rs` L499–577); terminal phases/barriers (`mod.rs` L682–780).
- **Output collection/sink.** `OutputLimits` default 2000 lines/50 KiB (`mod.rs` L119–156); `BoundedCollector` API (`collector.rs` L275–594); `OutputExcerpt` (`mod.rs` L175–233); `ExecutionSink::progress`/`NullSink` (`mod.rs` L435–448); `StreamCaptureReport`/`StreamStop` (`mod.rs` L629–668); Unix `DrainReport`/`DrainStop` (`unix.rs` L1922–1974).
- **Timing/output limits.** Windows `SUPERVISOR_POLL_SLICE = 10 ms`, `TERMINATION_SETTLEMENT_BOUND = 500 ms` (`windows.rs` L1160–1162); Unix `TERM_GRACE`, `KILL_SETTLE_BOUND = 500 ms`, `FINAL_DRAIN_BOUND = 100 ms`, `FINAL_DRAIN_MAX_BYTES = 1 MiB`, `OUTPUT_READ_CHUNK = 8192`, `READ_CHUNKS_PER_TURN = 16` (`unix.rs` L140–157). Spec policy table authoritative (spec L274–284). Windows has no final-drain constants/reader yet.
- **Future/absent interfaces (not designed here):** no named-pipe pair/security type, overlapped operation type, reader state machine/seams/reports, or reader fields in `WindowsLease`/`WindowsBackend`.

## 6. Native evidence index

| Finding | Artifact / lines | Observed result | Verification status |
|---|---|---|---|
| Named-pipe creation + immediate client + identity | `%TEMP%\gev-d1e1-0238\src\main.rs` L27–30; design eval L9,L17 | One-instance inbound overlapped pipe, immediate `CreateFileW` client without connect; both endpoint PIDs matched current process. Default-descriptor client open failed access-denied in restricted environment; pipe tests ran outside sandbox. | Design evaluation reported live Win32 calls from preserved source; raw logs absent; not rerun here. |
| Pending overlapped read / zero-length write | d1e1 `main.rs` L31–35; design eval L17 | Pending read unsignaled for 50 ms after zero-length `WriteFile`; later data signaled it. **No successful zero-byte read observed.** | Reported observation; does not establish zero-byte completion behavior or guarantee. |
| Late `CancelIoEx` after completion | d1e1 `main.rs` L36–37; design eval L17 | `CancelIoEx` failed 1168 but completion still delivered one byte. | Reported completed-before-cancel; no simultaneous-cancellation guarantee. |
| Cross-thread cancellation | d1e1 `main.rs` L38–41; design eval L17 | Different thread canceled pending read; completion error 995. | Reported real abort; did not observe stuck driver or transfer after issuing-thread exit (L17,L19). |
| Broken-pipe EOF | d1e1 `main.rs` L47–48; design eval L17; `SE2B1B-C1-E1-probes/checks.rs` L480–505 + `results.txt` L2100–2105; `SE2B1B-C1-R2-E1-probes/additional.txt` L1100–1105 | Buffered synchronous reads ended error 109. Archived anonymous-pipe refusal probe saw writer close yield `ERROR_BROKEN_PIPE` after manual/owner close. | Design probe reported; archived probes are anonymous-pipe standard-handle evidence, not named-pipe byte-stream EOF proof; not rerun here. |
| Stable operation storage/unwind | Design eval L19,L58–71 | Not established; unwind ownership/leak freedom explicitly unproven. Pi probe uses stack `OVERLAPPED`/event and is not a template (L21–25). | Missing evidence; R1 requirement only. |
| Restricted inheritance/reverse leak | `gev-d1e1-0238\src\bin\stdspawn.rs` L42–47; design eval L16,L19; `SE2B1B-E1-EVALUATION-CODEX.md` L97 | Listed writer worked; unlisted failed; unrestricted launch and Rust `Command::output()` leaked a third byte. Archived E1 evidence: unlisted event failed, listed succeeded, stdin EOF/merged writes observed. | Reported native evidence; toolchain-specific; not rerun here. |
| Pi exploratory probe | `gev-se2b-probe\src\main.rs` L158–192, L194–231, L234–323, L333–429; design eval L21–25 | Exploration only; eval documents null-vs-`INVALID_HANDLE_VALUE`, null overlapped connect, unchecked APIs, stack I/O release after timeout, no completion-ready cancel staging. | Available source, not rerun; unsuitable template. |

## 7. Verification navigation map

Existing reusable infrastructure:

| Area | Path / symbol / lines | Notes |
|---|---|---|
| Process fault seams | `ai/src/exec/windows.rs` `test_seams` L190–765 | Cancel stages, pre-resume barrier, forced failures, panic/close protection, captured spawn, counters; no reader seams. |
| Worker/fixture guards | `windows.rs` `test_fixture_support` L767–863; `FixtureGuard` L5062–5096 | Active worker counts, cancel/join teardown, fixture serialization. |
| Helper/test fixtures | `windows.rs` L4546–5096: `helper_exe` L4725, `create_pipe_pair` L4807 (anonymous `CreatePipe`), `test_child_stdio` L4819, `suspended_process_for_test` L4827, `make_spec` L4861, `run_supervisor` L4914, `read_pipe_to_eof` L5016, `TestProcess` L4944 | Process/job and anonymous-pipe only; no named-pipe/DACL/overlapped fixture. |
| Inheritance regression | `windows.rs` L6404–6506 | Two-handle list, excluded inheritable event control, parent copies; no named-pipe writer/server/event or reverse-leak test. |
| Probe watchdog runners | `SE2B1B-E1-probes/run.py` L20–36; `C1-E1`/`C1-R2` `run.py` L20–36; `fixture.rs`/`checks.rs` | Outer kill-on-close job, suspended test host, bounded wait, fresh scratch dirs, scratch-only fault injection. Process probes only. |
| Unix reader/drain reference | `ai/src/exec/unix.rs` L1922–2199; tests L3060–3218 | Semantic reference; not Windows evidence. |
| Collector/sink tests | `collector.rs` L658–1194; `mod.rs` L119–448 | Retention/redaction/snapshot semantics; reusable for delivery. |

Accepted 1c verification requirements map (`SE2B1-DESIGN-EVALUATION-CODEX.md` §6 L118–121; §3/§4 L58–89):

| Requirement | Existing coverage | Missing coverage |
|---|---|---|
| Pair creation, DACL/restricted token, remote rejection, preoccupied name, foreign first client, bounded fail-closed/fresh retry | Design probes only | All production/tests. |
| Endpoint PID identity before inheritance | Design probe only | Production check + mismatch/indeterminate tests. |
| Restricted inheritance with named-pipe writer/server/event non-inheritance; parent copies/stdin writer close; reverse leak mitigation | Process/event inheritance L6404–6506; E1 probe listed/excluded/stdio EOF/merged writes | Named-pipe list/non-inheritance tests; reverse leak mitigation is host-enablement gate (deferred). |
| Stable overlapped operation/address, sync/pending, zero-read then data, `BROKEN_PIPE`/`NO_DATA`, cancel/reap, late data/completion, cross-thread owner, panic/consumer safety | None on Windows; probes only | All production, `Send` proof, seams/tests incl. pending-before-cancel and completion-withheld. |
| Bounded final drain, cap/cap+1, flood, read failure before drain, sticky `capture_failed`, lower bounds | Unix `DrainReport`/tests L1922–1974,L3098–3218; collector tests | Windows reader drain/capture tests. |
| Reader-specific `Failed`/quarantine, independent settlement, lost job + pending reader, process-only/reader-only retry | Neutral custody tests L2229–4035; panic-safety record L68–104; Windows process-only | Reader lease proof fields/reports/tests; registered-path integration deferred 1e. |
| Deterministic seams: read issue/publication, callback, drain, send, quarantine, retry, abandonment | Process seam framework L190–765 | Reader seams/gates and forced zero-read/incomplete/cancel-failure-withheld-completion. |
| Timing bounds, elapsed measurement, resource baseline/watchdog | Probe watchdog L20–36; process timing tests | Reader timestamp/control tests; ToolHelp/resource baseline and SE2b-R1 deferred 1e (eval L121; spec L364–371). |
| Collector delivery, callback panic/disabled consumer, discarding sink | `BoundedCollector`, `OutputSnapshot`, `ExecutionSink`; collector tests | Windows reader delivery/discard-on-panic path. |

## 8. Missing information and limitations

- Hana evaluation (`SE2B1B-F-E1-EVALUATION-HANA.md`) repo archive absent; copy is in reference bundle (sourced from Downloads). Native probe results were implementation-reported; only neutral custody 20/20 was rerun.
- Original design probes exist only under `%TEMP%`, not the repository; raw output logs were not found. Observations come from the design evaluation and do not establish worst-case latency, leak freedom, safe Rust ownership, other Windows versions, simultaneous cancellation, stuck-driver handling, successful zero-byte read, or transfer after issuing-thread exit.
- No SE2b.1c production implementation, reader seams/tests or named-pipe/DACL fixtures exist.
- `ai/Cargo.toml` L81 omits `Win32_System_IO` (needed for overlapped I/O); design eval §7 L134 requires documenting extra features beyond JobObjects/Pipes/IO baseline. No dependency changes.
- No compilation, tests, experiments or commits; locations pinned to HEAD `70135c8`.
