# SE3-A — source-validated implementation plan

**Design deliverable only · no production code, no host enablement, no implementation branch created**

- Agent: Pi
- Started: 2026-12-22 23:51:21 +0800 (CST)
- Completed: 2026-12-23 00:06:29 +0800 (CST)
- Baseline: `feat/se2-host-safety` at `76a5d916f134d12f35149986f4d84b3421c37b2a`
- Authority read: `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md` (in-repo copy, SHA-256 prefix `A74F45954FB449B2`, 734 lines; the prompt's sibling `gev-docs/` path does not contain this file), complete Section A and the Session/lifecycle, integration, acceptance and exclusion sections; `MAP.md`; `docs/ENGINEERING.md`; `C:/Users/ncode/scripts/gev-docs/SE0-FINAL-AMENDED-SPECIFICATION.md` (`91E0858C299E`); `SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md` (`D1686C7F5BED`); `context/SE2-H-IMPLEMENTATION-PLAN-PI.md` (`B44E2917A816`); H-E1/H-E2/H-E3 records.
- Policy governing every choice below: explicit effective `SHELL` capability authorizes autonomous execution; no approval cards, confirmation prompts, approval APIs or per-command consent. Ordinary question-and-answer and generation-only routes stay off by default for logging. No logging, approval-removal or host-attachment work is part of SE3-A.

## 0. Readiness blocker: do not create an implementation branch yet

| Gate | Evidence at the baseline revision | State |
|---|---|---|
| Final SE2-H release packaging | Run `51083516651`, head `76a5d91…`, workflow `release packaging`, attempt 2: all four `package` jobs and `assemble` succeeded; `publish` skipped (`workflow_dispatch` verification, not publication) | **Passed** |
| Final SE2-H full test CI | Run `51083506803`, head `76a5d91…`, workflow `test`, attempt 1: **failure**. `test (windows-latest)` failed in the `gev-ai (ai package)` step on `exec::windows::tests::transport::native_powershell7_fidelity_unicode_multiline_and_utf8_output` (`ai/src/exec/windows/tests/transport.rs:980`): expected `…|世界 héllo|…`, observed `…|?? h�llo|…`; 632 passed, 1 failed. `test (macos-15)` and `lifecycle (macos-15)` were cancelled; the other jobs passed. | **Not passed** |

The final full CI gate is not green (and the Apple-Silicon macOS legs of that run did not complete). **No implementation branch is proposed, created, or cut from `76a5d91` until a final full-CI run at the chosen baseline passes**; the Windows console-encoding failure must be investigated/resolved and the full matrix re-run under the existing milestone rule. Release packaging alone is insufficient. This plan may be reviewed now; implementation branching waits for that gate.

Pre-existing working-tree state, not created by this task and left untouched: `MAP.md` modified (policy-amendment wording), `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md` untracked (owner/authoritative design copy).

## 1. Invariant and scope

**Invariant.** Within one embedded `gev` process, no second shell execution may be admitted until the previous execution's ownership is demonstrably settled.

For SE3-A, "settled" means: the registry has no charged entry (in any phase/owner state) and no live `CustodyDeposit` capability that could still publish a native owner; or a sticky accounting fault makes admission fail closed. Acknowledgement, report eviction, an empty `outstanding()` list, a returned `ExecResult`, a Session-level barrier, or capacity availability do not establish settlement.

SE3-A delivers only:

1. A1: an opt-in, sticky, per-core embedded binding with a per-handle marker, on the existing custody cores; old/unbound handles and recreated facades are rejected once bound.
2. A2: that embedded admission predicate is evaluated inside the existing reservation map lock, before eviction, charge or insertion.
3. A3: an admission fence for outstanding `CustodyDeposit` capabilities (including clones) across entry removal, with checked accounting and fail-closed publication.
4. A4: the private CLI owner shape that retains the concrete platform executor and the same `Arc` attached to Session, with one serialized `Driver` owner. **A4 adds the module and structural tests only; it does not construct or attach the owner on any production route in SE3-A.** Route composition is C; shutdown/retirement reporting is B.

No new custody system, charge, lease, report, policy knob, resource-policy change, logger, execution loop, daemon/editor integration, approval interface, or native supervision change is introduced.

## 2. Source integration points and existing behavior

Line references are the baseline `76a5d91`.

| File / symbol | Existing behavior (verified) | SE3-A change |
|---|---|---|
| `ai/src/exec/custody.rs` `ResourceState` 490, `ResourceStatus` 511, `EntryState::charged` 527–531 | `charged()` is true when the phase does not release the barrier, or `acquisition_unknown`, or `owner != Disposed`. It already covers running, cleaning, unresolved, failed, ownership-lost, disposing, reclaimer, quarantine, awaiting/depositing, retained and unknown owners. | Use this predicate unchanged for admission. Do not invent a parallel state test. |
| `RegistryMap` 634–637; `RegistryInner` 711–737; `CustodyRegistry` 1054–1107 | `Clone` shares the `Arc<RegistryInner>` only. No per-handle identity exists. `closed` is set under the map lock by `shutdown` 1346–1362. | Add sticky `embedded_bound` in `RegistryMap`; immutable per-handle `caller_bound` copied by `Clone`; `bind_embedded()`; checked counter/fault fields on `RegistryInner`. |
| `CustodyRegistry::reserve` 1183–1267 | Closed pre-check, `ensure_reclaimer`, map lock, closed re-check, duplicate dispatch, `active` charged count, capacity 64, report count / acknowledged-report eviction at `2*capacity`, insert `Running/Active` row and dispatch index. | Insert embedded refusal (unbound caller, active != 0, pending deposits != 0, or accounting fault) under the same map lock, before eviction and insertion. Reuse the existing `active` scan. Ordinary (unbound to a non-embedded core) behavior and error text stay as-is. |
| `EntryState::charged` usages; `resources` 1276; `outstanding` 1320; `acknowledge` 1502 | `resources()` scans all entries including evicted/retained; `outstanding()` hides barrier-released retained rows; early acknowledgement is ignored until a barrier-releasing phase. | No change to report/ack/eviction semantics. Admission scans `map.entries` via `charged()`, never `outstanding()` or `resources()` snapshots. |
| `CustodyDeposit` 2163–2211; `CustodyReservation::deposit_handle` 1719–1728; `register` 2182; `Clone` 2169–2180; `Drop` 2197–2211; `rollback_if_empty` 1741–1753 | Per-entry `live_deposit_handles` increments under the entry lock in `register` (clones included) with `saturating_add`; `Drop` takes map lock then entry lock, decrements it, clears `AwaitingDeposit` at zero, removes an evicted row; empty rollback removes the entry while capabilities may exist; a late deposit after removal resurrects/inserts a charged `Retained`/`Failed` row (`retain_unexpected_owner` 891). | Add one registry-local checked counter of live counted capabilities (`RegistryInner`), incremented before exposure (including clones) and decremented exactly once in `Drop` under the map lock; add a publication-in-progress guard and sticky accounting fault flag. Preserve rollback and all ordinary tests. |
| `CustodyDeposit` embedded in leases: Unix `OwnedProcess.deposit` set at `unix.rs:545` (post-fork), cleared by `make_inert` 803–806 called from `disarm_drop` 1065; Windows `ReaderLease.1` attached at `windows/reader.rs:326–333`, cleared by `disarm` 335–337 called from `WindowsBackend::disarm_drop` `windows/lease.rs:956–963` | Deposit capabilities live inside leases and are **dropped during disarm before terminal publication** in `settle`, `transfer`, quarantine, retry and `finish_unwound` paths. `CustodyDeposit::Drop`'s map→entry lock order is required and must not be called while holding those locks. | Keep the single Drop path unchanged in lock order; document why early disarm drops are covered by the still-charged entry (Section 5). Do not move deposit drops out of leases. |
| `CustodyDeposit::on_owned_drop` 2192–2194; `finish_unwound` 1550–1700 | Consumes a capability, claims under map→entry, observes (hooks caught), publishes terminal/quarantine/retained rows, then the consumed `CustodyDeposit` drops. If `finish_unwound` itself unwinds after removing/without a row, `LeaseOwner` forgets the lease and the implicit `Drop` would run. | Add explicit publication state so a `Drop` during an incomplete publication does not decrement/release the fence; set the sticky fault and leave the fence closed. Returned/caught hook panics still publish truthful charged rows through existing paths. |
| `ai/src/exec/unix.rs` wrapper `CustodyRegistry` 1085–1144; `UnixShellExecutor` `unix_shell.rs:555–576` | Wrapper supports reserve/status/outstanding/shutdown/abandon/acknowledge; no `resources()` and no embedded binding. `new()` creates a fresh core; `with_registry` shares one; `registry()` returns a clone. `execute` calls `spec_from_prepared` then `registry.reserve` before collector/fork (`unix_shell.rs:617–623`). | Add wrapper/facade `resources()`, pending view, `for_embedded_host`/bound constructor. Keep `execute` order and `SpawnFailed` mapping. No new Unix process-global anchor. |
| `ai/src/exec/windows/registry.rs` 19–34; `WindowsOwnershipRegistry`, `WindowsShellExecutor` `transport/executor.rs:83–106` | `new()` gets an unbound clone of a function-local `OnceLock<CustodyRegistry<WindowsBackend>>` anchored core; facades share it; shutdown is process-terminal; `resources()` exists. `run_prepared` validates/spec-prepares, then `execute_with_output_using_policy` measures commit at `supervision.rs:429`, calls `reserve_pre_creation` at 446 (which reserves then creates a deposit at `registry.rs:65–68`), then installs job/stdio/process. | Move the `OnceLock` to one module-level shared core; add a bound-cloning `for_embedded_host` constructor on `WindowsOwnershipRegistry`/`WindowsShellExecutor`; add pending view. Old/recreated `new()` handles remain unbound and are refused once the core is bound. Refusal remains before job/stdio/process creation (the prior commit measurement is read-only). |
| `ai/src/exec/mod.rs` | `ResourceState`/`ResourceStatus` are public types in a private module; Windows transport re-exports them (`windows/transport.rs:42`); Unix `exec::unix::CustodyRegistry` lacks the view. | `pub use custody::{ResourceState, ResourceStatus};` in `exec/mod.rs`; preserve the existing `exec::windows_shell::{ResourceState, ResourceStatus}` paths. Trait `ShellExecutor` unchanged. |
| `ai/src/session.rs` attachment APIs 1174–1215, 1442–1530, 2500–2587 | Session holds at most one `Arc<dyn ShellExecutor>`; replacement/attachment refused while execution active or custody outstanding. `attach_executor`, `attach_exec_scope`, `refresh_custody_hold`, `shutdown_executor` are the existing public boundaries. No production host calls them. | No Session behavior change in A. A4 attaches through the existing API. B later adds the hold query and retirement/exit composition. |
| `cli/src/session_driver.rs` `Driver` 36–253; `cli/src/ask.rs` `run_turn` 255–289; `cli/src/command.rs` 469; `cli/src/prepare.rs::dispatch_after_prepare` 499–521; `cli/src/main.rs` module list 126–145 | `Driver` privately owns `Session`; one-shot asks construct `Driver::new` and call `drive`; daemon uses `Driver` too; `run_turn` is shared with command generation. No `cli/src/embedded.rs` exists. | A4 adds private `cli/src/embedded.rs`, declares it in `main.rs`, and adds only the minimal `Driver` forwarding needed to attach an executor. Production `ask`/`prepare`/`command`/daemon paths are unchanged in A. |

## 3. A1 — Registry binding

### State and minimal API

In `ai/src/exec/custody.rs`:

```rust
struct RegistryMap {
    entries: HashMap<CustodyId, EntryShared>,
    by_dispatch: HashMap<DispatchId, CustodyId>,
    embedded_bound: bool,            // sticky; never cleared; written under map lock
}

pub(crate) struct CustodyRegistry<B: CustodyBackend> {
    inner: Arc<RegistryInner<B>>,
    caller_bound: bool,              // immutable per handle; Clone copies it
}
```

`RegistryInner` gains `deposit_authorities: AtomicUsize` and `deposit_accounting_fault: AtomicBool` (A3). No unbind API, no public flag setter, no reset.

```rust
// private/new method on the core, crate-visible through the concrete facades
fn bind_embedded(&self) -> Result<CustodyRegistry<B>, String>
```

Under the map lock: refuse if `closed` (load under the same lock), if `caller_bound` is already true, if `map.embedded_bound` is already true, or if `deposit_accounting_fault` is set. Otherwise set `map.embedded_bound = true` and return a clone with `caller_bound = true`. The original handle is not mutated. `Clone` copies `caller_bound`.

`reserve` computes `active` once (existing scan over `map.entries`, `charged()`) and applies, under the existing map guard, before duplicate/report-eviction/insertion:

```text
if map.embedded_bound:
    if !self.caller_bound: refuse (unbound handle on embedded core)
    if deposit_accounting_fault: refuse (fail closed)
    if active != 0: refuse (ownership not settled)
    if deposit_authorities != 0: refuse (publisher/late-deposit capability live)
```

Refusal has no map mutation. The check is before report-capacity eviction and insertion; no new row, no eviction, no lost owner. `closed` checks and `ensure_reclaimer` behavior remain where they are (the existing startup is not a custody charge or execution native resource; refusal is before job/stdio/process/fork). On refusal the executors map the error to their existing pre-spawn `SpawnFailed`/`Err` path with `custody_id: None`.

### Windows: verify the anchor

- Move `static CORE: OnceLock<CustodyRegistry<WindowsBackend>>` from inside `WindowsOwnershipRegistry::new` (`registry.rs:24`) to one module-level private static/helper. `new()` continues to clone this **unbound** handle for every facade.
- Add `WindowsOwnershipRegistry::for_embedded_host() -> Result<Self, String>` (and `WindowsShellExecutor::for_embedded_host`) which does `anchored_core().clone().bind_embedded()?` and stores the returned **bound** handle. The `OnceLock` itself remains unbound; only the private bound clone is held by the embedded facade.
- Consequences: an older `WindowsShellExecutor::new()` facade holds an unbound handle to the same core and is refused once bound; a recreated facade is likewise refused; binding is once per process; a closed core cannot be bound (`shutdown` set `closed` under the map lock); shutdown through any handle closes the same core and is process-terminal.

### Unix: verify instance ownership

- There is no process-global Unix core at baseline (`UnixShellExecutor::new` creates a fresh core; `with_registry` shares one). Add `CustodyRegistry::for_embedded_host(&self) -> Result<CustodyRegistry, String>` on the public wrapper, returning a bound handle sharing the core, and `UnixShellExecutor::for_embedded_host() -> Result<Self, String>` creating one fresh registry and binding it. `UnixShellExecutor::with_registry(bound)` and `registry()` clones inherit `caller_bound`; an old clone taken before binding stays unbound and is refused. A second bind or bind after shutdown is refused.
- **Residual, explicit host rule:** binding is per registry instance, not process-global. A separately constructed `UnixShellExecutor::new()` creates a different core and is unaffected. The embedded CLI therefore has exactly one executor construction site, in private `embedded.rs`; no other CLI code may construct `UnixShellExecutor`, `with_registry`, or call `exec::unix::execute_process*`. This is structurally enforced by the private owner in A4 (and can be pinned by a source-level CLI test); it is not replaced by a new Unix global because that would change ordinary multi-registry tests/semantics and is not required for the embedded host contract.

### Facade view API

- `pub use custody::{ResourceState, ResourceStatus};` in `exec/mod.rs`, preserving Windows re-exports.
- Add `resources(&self) -> Vec<ResourceStatus>` on Unix `CustodyRegistry` wrapper forwarding to `inner.resources()`; add `resources()` and `pending_deposit_authorities() -> Result<usize, String>` (A3 view; `Err` on accounting fault) on both `UnixShellExecutor` and `WindowsShellExecutor` inherently (not on the trait). Windows already has `resources()`; reuse it.
- No downcasting, no second facade/registry per turn.

## 4. A2 — Atomic admission

In `CustodyRegistry::reserve`, reuse the existing map lock and `active` computation. The final decision and entry insertion are one critical section:

1. Keep both closed checks, `ensure_reclaimer`, duplicate-dispatch check, capacity/report checks in their existing order for ordinary registries.
2. Compute `active = map.entries.values().filter(|s| s.lock().charged()).count()` once.
3. When `map.embedded_bound`, evaluate the Section A1 predicate (caller bound, no fault, `active == 0`, `deposit_authorities == 0`) **before** the report capacity/eviction block and before insertion. Refusal returns immediately, leaving the map untouched.
4. If admitted, run the existing capacity check (for the embedded path `active == 0` is already demanded, so capacity is not the limiting rule for embedded; ordinary capacity remains 64), report limits/eviction unchanged, then insert the `Running/Active` row and `by_dispatch` index. Insertion is the linearization point of admission success.
5. `shutdown` continues to set `closed` under the same map lock before snapshotting/evaluating entries; binding uses that same lock; therefore bind/close/admit are totally ordered.

**Every charged ownership state is covered** because the scan calls `EntryState::charged()` on every map entry, not a filtered subset:

- Running, Cleaning, Unresolved, Failed, OwnershipLost rows (barrier held);
- Reclaimer, Quarantined, Disposing, Depositing, AwaitingDeposit, Retained and UnknownAcquisition owners (non-`Disposed` or `acquisition_unknown`);
- acknowledged and evicted charged rows (`report_evicted` does not change `charged`);
- synthetic exceptional duplicate entries (same dispatch/execution IDs, separate `CustodyId`);
- rows hidden from `outstanding()` because their phase releases the barrier while an owner remains retained/disposed-in-progress.

`Active` with `phase == Reclaimed/Abandoned` and `owner == Disposed`, no `acquisition_unknown`, is uncharged and does not block; a pending capability in `deposit_authorities` still blocks until it is dropped (A3). This exactly implements "only confirmed disposal or empty rollback with no remaining publisher permits reuse."

Refusal must not consult `outstanding()`, Session metadata, or a separate snapshot; a second reservation from two handles/threads is serialized by the one map lock.

## 5. A3 — Deposit authority accounting: proof, correction, and smallest safe design

### Existing lifecycle facts

- `CustodyReservation::deposit_handle` (`custody.rs:1719`) creates a `CustodyDeposit`, registers it, and returns it. Internally `reservation.deposit_handle` is called post-fork on Unix (`unix.rs:545`) and immediately after reservation on Windows (`registry.rs:65–68`); `ReaderLease::attach` (`windows/reader.rs:326`) creates another capability from the same reservation, and `Clone` creates independent capabilities.
- `rollback_if_empty` (`custody.rs:1741`) removes the row when `phase == Running && owner == Active`, even if live deposit capabilities exist; this ordinary behavior is pinned by existing tests (`unused_deposit_handle_does_not_charge_empty_rollback`, `b3_rollback_racing_in_flight_deposit_cannot_remove_owner`, `b4_*`, `b5_*`). A late deposit after removal is retained in a charged row by `retain_unexpected_owner` (MissingDeposit/InvalidDeposit).
- A per-entry `live_deposit_handles` count already exists for `AwaitingDeposit` cleanup. It disappears with the row on rollback, so it cannot fence admission after removal.
- Deposit capabilities are also carried inside backend leases: Unix `OwnedProcess.deposit` (`unix.rs:545`) is cleared by `make_inert` (`unix.rs:803–806`) during `disarm_drop` (`unix.rs:1065`); Windows `ReaderLease`'s second field (`windows/reader.rs:298–337`) is cleared by `ReaderLease::disarm` from `WindowsBackend::disarm_drop` (`windows/lease.rs:956–963`). Disarm runs **before** terminal publication in settle/transfer/quarantine/retry/unwind paths. Therefore a literal rule "every decrement happens after publication" is false for existing accepted mechanisms.

### Verdict

**The registry-local counter is sound and necessary as an admission fence, but the proposal as literally stated has two correctness gaps that must be corrected:**

1. **Early disarm drops.** Existing lease-carried capabilities drop during `disarm_drop`, before publication. They are safe to decrement there because the entry still exists and `charged()` remains true until terminal owner disposal/removal, and because `finish_unwound`'s outer capability remains counted until publication returns. The correct rule is: *each capability decrements exactly once, in `CustodyDeposit::Drop`, while holding the registry map lock, after that Drop's entry-state cleanup/removal; publication of a consumed capability's row completes before its implicit Drop.* Do not attempt to move deposit drops out of leases or to force all decrements after publication: that would alter accepted unwind/native mechanisms and risk count leaks.
2. **Publication unwind.** If `finish_unwound` itself unwinds (not a caught backend hook) after claiming/missing an entry, `LeaseOwner` forgets the actual lease and the consumed `CustodyDeposit`'s implicit `Drop` runs during unwinding. An unguarded decrement would drop the fence to zero while no charged row exists and native ownership has been lost. Add a one-byte publication state (`Unused`, `Publishing`, `Published`) to `CustodyDeposit`: `on_owned_drop` sets `Publishing`, calls `finish_unwound`, sets `Published`, then returns and drops. `Drop` during `Publishing` does **not** decrement, does **not** clear an awaiting row, sets the sticky accounting fault, and leaves admission closed forever for this process. This is a smaller correction than changing lease/unwind ownership: no extra lock, lease, charge, report or thread.

If a strict alternative is required instead of the publication-state guard, no smaller mechanism was found that preserves ordinary empty-rollback semantics and the post-fork no-new-lock rule: keeping a tombstone entry changes rollback visibility/reports; a map-locked pending set adds a post-fork lock. The atomic counter plus the one-byte guard is the smallest design that closes the gap.

### Required implementation details

- **Counter and checks.** `RegistryInner.deposit_authorities: AtomicUsize` (starts 0) and `deposit_accounting_fault: AtomicBool` (starts false). Use `fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))` at registration and `checked_sub(1)` at decrement; never wrap. Overflow/underflow sets the sticky fault and does not corrupt the count. Use `SeqCst` for the count/fault and keep the count read under the map lock in `reserve`; Drop's decrement occurs while the map lock is held. The mutex provides the ordering with entry state/map removal; atomics provide lock-free registration.
- **No new lock on the post-fork path.** `register` remains lock-free with respect to the registry map (no map lock); it takes only the existing entry lock and the atomics. It increments the registry counter and the per-entry `live_deposit_handles` (both checked; set fault on saturation) before returning/exposing the capability. `deposit_handle` creates then registers before return; `Clone` constructs then registers before returning the clone.
- **Clone and Drop.** `Clone` requires a live source capability; it cannot race the source's drop because `Clone::clone` borrows it. Incrementing before returning the clone guarantees the count never drops to zero while a new link exists. `CustodyDeposit` gains private fields `counted: bool` and `publish: DepositPublish`. A counted capability's Drop decrements the counter exactly once under the map lock, after the existing `live_deposit_handles` update / `AwaitingDeposit` clear / evicted-row removal; a faulted/uncounted capability is `counted=false` and does not decrement the registry counter again. Keep the existing `Drop` lock order (`map -> entry`); never drop a capability while holding either lock (existing contract).
- **Infallible `Clone` vs checked failure.** Because `Clone::clone` returns `Self`, a checked increment failure sets `deposit_accounting_fault` and returns a handle with `counted=false` (still update per-entry count if possible, or leave fault blocking). `deposit_handle` may follow the same pattern so its callers need no new fallible signature on the post-fork path. Admission refuses on the fault. Binding refuses if the fault is already set; if it occurs after binding, admission and the read-only pending view fail closed.
- **Publication vs rollback.** `claim_in_flight_deposit` already takes map→entry and changes owner to `Depositing`, so `rollback_if_empty` cannot remove a row an in-flight deposit is publishing. `finish_unwound`'s MissingEntry path calls `retain_unexpected_owner` under map lock and inserts/resurrects a charged `Retained`/`Failed` row before returning; the outer capability's count is held until its implicit Drop after that. Concurrent duplicate late deposits each retain separately; all are charged rows and all count until dropped. No zero gap exists.
- **Failed publisher / permanent block.** Unused capability dropped after rollback: decrements; reuse permitted once no other charged row/capability exists. Publication with a backend hook panic: existing catch-and-retain paths publish a charged `Failed`/quarantined/retained row; reuse stays blocked because actual ownership is unresolved (explicit disposal/abandonment/process exit as today), not because the counter leaked. A panic that escapes publication itself, a leaked/stuck live capability, or a checked-accounting fault deliberately keeps the fence closed permanently for the embedded process (fail closed); there is no automatic cleanup, unbind, or automatic abandonment.
- **Poisoning.** Existing map/entry locks recover via `unwrap_or_else(|e| e.into_inner())`; do not replace that with panic propagation. Atomics are not poisoned. The fault flag is monotonic and cleared only by process death (never by an API). `Drop` during an unwind must not panic (set the fault with a store, return).
- **Read-only view for B.** Add `pending_deposit_authorities(&self) -> Result<usize, String>` (or equivalent small view exposing `count` and fault) on the concrete facades/wrapper. `Ok(n)` is the live capability count; `Err` means accounting inconsistent/faulted. B must treat `Err` as unresolved host health, never as zero. This is not a report/charge; no IDs are invented for capabilities.
- **Existing per-entry count.** Keep `live_deposit_handles` for `AwaitingDeposit` semantics. Its updates use checked arithmetic too and set the same fault on overflow/underflow so the two counts cannot silently diverge. Ordinary registries do not consult the new fault for ordinary admission; binding and embedded admission do.

### Requested analysis summary

| Question | Result |
|---|---|
| Atomic ordering/visibility vs map lock | Sound with `SeqCst` + authoritative read under map lock. Drop decrements under map lock; register increments lock-free before exposure. The only 0→1 transition is a first capability from a reservation whose charged row is already in the map; a clone always has a live source count, so a concurrent admission can never see zero while a new capability exists. |
| Clone/Drop behavior | Clone increments before return; source cannot drop while borrowed; Drop decrements once under map→entry after entry cleanup; disarm-time lease drops are covered by the charged row; publication panic uses the `Publishing` guard. |
| Publication vs rollback | Existing `claim_in_flight_deposit` map→entry claim and `retain_unexpected_owner` insertion order preserve no-gap; outer capability count survives until publication completes; rollback still removes an empty row as before. |
| Duplicate late deposits | Each capability counts; first missing deposit resurrects/adds charged row, later duplicates create charged synthetic rows; after all capabilities drop the charged rows still block admission. |
| Panic/poisoning | Backend hook panics are already caught and retained; publication unwinds are newly guarded fail-closed; locks recover from poison; fault is sticky. |
| Checked accounting/inconsistency | `checked_add`/`checked_sub`/`fetch_update`; overflow/underflow sets fault, never wraps; uncounted handles do not double-decrement; binding/admission/view fail closed. |
| Lock ordering/deadlock | No new lock; register takes entry only + atomics (post-fork safe); Drop/admission take map→entry; no backend/logging/native call under locks. |
| Last publisher zero race | Impossible under the stated invariants; proven by the first-link/clone/source-borrow and publication-before-Drop arguments, with the MissingEntry insertion under map lock before decrement. |
| Failed publisher permanent block | Only on an unrecoverable publication unwind/accounting fault/leaked capability, deliberately (fail closed). Ordinary hook failures retain a charged row and ordinary unused drops release. |

## 6. A4 — Embedded owner validation

### Current CLI shape

- `ask.rs::run_turn` 255–289 constructs `Driver::new` 274 and calls `driver.drive` 276; `command.rs:469` reuses `run_turn`; `daemon.rs` uses `Driver` for retained/daemon turns. `Driver` privately owns `Session` (`session_driver.rs:36–60`) and exposes `new`, `new_with_id`, `from_session`, `into_session`, `drive`, `wait_for_worker`, `cancel`.
- `Session::attach_executor` (`session.rs:1174–1190`) takes `Arc<dyn ShellExecutor>`, checks `execution_attachment_refusal` after refreshing custody, and stores it; `attach_exec_scope` 1192; `shutdown_executor` 2500; `cancel`/`cancel_execution`/`reset` require `&mut Session`. No host currently attaches an executor.

### Validated private owner (`cli/src/embedded.rs`)

The proposed module is viable with these exact constraints:

```rust
// private module; `mod embedded;` in main.rs (no `pub`)
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
type PlatformExecutor = ...; // UnixShellExecutor on Unix, WindowsShellExecutor on Windows

pub(crate) struct EmbeddedOwner {
    executor: Arc<PlatformExecutor>, // concrete, retained for resources()/pending view
    driver: Driver,                  // sole owner of Session; never exposed
}
```

- **Construction:** `EmbeddedOwner::new(driver: Driver) -> Result<Self, String>` builds/binds `PlatformExecutor::for_embedded_host()` (one site, once per process route), stores `Arc<PlatformExecutor>`, coerces a **clone of that same Arc** to `Arc<dyn ShellExecutor>` (unsized coercion, no downcast), and attaches it through a minimal new `Driver::attach_shell_executor` forwarding method (`driver.session.attach_executor(...)`; same for `attach_exec_scope` when C needs it). The fresh Session has no active execution/custody so attachment succeeds; any partial failure after binding is handled by the future B finish path and never by recreating a facade. On unsupported targets no executor is constructed and the route refuses.
- **No escape hatches:** no `Clone`, no `Deref`, no `pub` accessor returning `Session`/`Driver`/`Arc<dyn ShellExecutor>`, no downcast, no `into_session`, no per-turn executor factory, no registry replacement. A4 adds only constructor + read-only concrete views (`resources`, `pending_deposit_authorities`) and structural tests. The owner is not constructed by `ask.rs`, `prepare.rs`, `command.rs` or daemon in A.
- **Serialization:** all Session operations are `&mut` methods on the one private `Driver`; the owner is the only holder. B will add the `execution_hold`/retire/report methods on `Driver` and `EmbeddedOwner` (using `Option<Driver>` or a private owner phase), and will keep one retiring driver and reattach the same executor Arc only after settlement. C will refactor `Driver::drive` into the single loop with an embedded interaction; no second loop/decision callback is introduced. Direct capability-authorized dispatch happens inside Session (B), so the owner exposes no approval/decision API. Cancellation/replacement/retirement all go through owner `&mut` methods; a consuming `finish` (B) makes use-after-retirement impossible.
- **Platform differences without duplicate ownership:** Windows binds the process-anchored core once; a concrete `Arc<WindowsShellExecutor>` retains `resources()`/pending and the same Arc is attached to Session. Unix creates/binds one registry instance; a concrete `Arc<UnixShellExecutor>` wraps it and the same Arc is attached. The owner has no platform-specific second registry/facade; only the type alias and constructor differ.

A4 tests are structural/unit where possible (no production route): construct an owner on Unix with an idle `Driver`/default config, assert `resources()` empty and pending view `Ok(0)`, assert no clone/escape by inspection and a compile-time `NotClone` bound or documentation compile-fail check; on Windows the constructor's anchor path is covered by the A1/A2 subprocess test, while owner construction is exercised in the B/C subprocess integration when the route exists. Keep module compiled without dead-code warnings via test/forward use or an explicit `#[allow(dead_code)]` on the A-only module until C uses it.

## 7. Dependency graph and recommended order

```text
A1 (binding state + facade constructors + view API)
 │
 ├──────────────► A3 (deposit counter/fault/publication guard)
 │                    │
 └──────────────► A2 ◄┘  (admission predicate uses A1 flag/marker + A3 count/fault)
                      │
                      ▼
                    A4 (private owner + concrete/trait Arc attachment + structural tests)
```

Recommended implementation checkpoints: **A1 → A3 → A2 → A4**. A3 precedes A2 so the admission predicate never ships reading a partially implemented fence and its lifecycle tests are independently reviewable. A1's binding API is independent of A3; A4 is last because it consumes both the facade constructors/views and the enforced invariant. Do not implement B/C/D changes in this plan.

## 8. Proposed minimal API and state delta (consolidated)

| Location | Delta |
|---|---|
| `ai/src/exec/custody.rs` | `RegistryMap.embedded_bound: bool`; `CustodyRegistry.caller_bound: bool` + `Clone` copy; `bind_embedded() -> Result<Self,String>`; `RegistryInner.deposit_authorities: AtomicUsize`, `deposit_accounting_fault: AtomicBool`; `CustodyDeposit { counted: bool, publish: DepositPublish }`; checked increment/decrement helpers; `pending_deposit_authorities() -> Result<usize,String>`; embedded predicate in `reserve`; publication-state guard in `on_owned_drop`/`Drop`; no change to `ShellExecutor` trait, capacity, reports, shutdown, abandon, native backend hooks. |
| `ai/src/exec/unix.rs` | `resources()` on public wrapper; `for_embedded_host()` on wrapper; existing `Clone` preserves marker. |
| `ai/src/exec/unix_shell.rs` | `UnixShellExecutor { registry: CustodyRegistry }` unchanged; `for_embedded_host() -> Result<Self,String>`; inherent `resources()` and `pending_deposit_authorities()` forwarding. `execute` reserve order unchanged. |
| `ai/src/exec/windows/registry.rs` | Module-level anchored `OnceLock` helper; `WindowsOwnershipRegistry::for_embedded_host()` binding a private clone; pending forwarding; existing `new()` stays unbound. |
| `ai/src/exec/windows/transport/executor.rs` | `WindowsShellExecutor::for_embedded_host() -> Result<Self,String>`; inherent pending view; existing `resources()` stays. |
| `ai/src/exec/mod.rs` | `pub use custody::{ResourceState, ResourceStatus};` preserve Windows re-exports. |
| `cli/src/embedded.rs` (new, declared in `cli/src/main.rs`) | Private `EmbeddedOwner` as Section 6; not constructed by production routes in A. |
| `cli/src/session_driver.rs` | Minimal `pub(crate)` forwarding for attach (executor/scope) used only by owner; no `drive`/daemon behavior change in A. |
| Tests | New tests in `ai/src/exec/custody/tests/{lifecycle,deposits,panics}.rs` and `support.rs`; new platform-facing `ai/tests/se3_a_admission.rs`; test-support counters in `ai/src/exec/unix.rs` and `ai/src/exec/windows/supervision.rs`; owner/CLI structural tests. |

## 9. Lock ordering and linearization points

**Existing and preserved order:** `registry map -> entry state -> {quarantine, terminal_retained}`. No backend hook, logging, I/O, wait, native call or foreign callback runs under registry locks. `CustodyDeposit` Drop remains `map -> entry`; it must never be dropped while either lock is held by the same thread. `reserve` keeps `reclaimer` startup locks outside the map lock; `finish_terminal` releases/drops the lease before taking the map lock. The new registration path takes **no map lock** (atomics + existing entry lock only), preserving the post-fork rule (`unix.rs:545`). The new admission check takes only the existing map→entry locks; the pending/fault reads are atomics under the map lock. `bind_embedded` takes only the map lock. No new lock is introduced.

| Operation | Linearization point |
|---|---|
| Embedded binding | Setting `map.embedded_bound = true` and returning the `caller_bound` clone while holding the map lock, after checking not closed/not already bound/not faulted. Sticky; no unbind. |
| Reservation success | Insertion of the `Running/Active` entry and `by_dispatch` index under the map lock, after the embedded predicate passed. |
| Reservation refusal | The map-lock observation of closed/unbound/active/pending/fault; no map mutation occurs. |
| Admission closure | `closed.store(true)` under the map lock in `shutdown` before snapshotting; races with bind/reserve are ordered by that lock. |
| Capability registration | Checked counter increment (and entry live-count increment) completed before the handle is returned; no handle exists before increment. |
| Capability unused drop | Existing entry cleanup/removal plus checked decrement while holding the map lock; no admission can interleave. |
| Capability publication | Claim/insertion under map→entry (MissingEntry insertion/resurrection) completes before the consumed capability's implicit Drop decrements while holding the map lock; a publication unwind sets the fault and leaves the fence closed. |
| Terminal settlement/removal | `finish_terminal` sets `owner = Disposed` (or keeps `Retained` charged) and removes an evicted row under map lock; only then is admission able to see active zero. |

## 10. Failure, rollback and recovery semantics

| Event | Behavior |
|---|---|
| Bind on closed core / already bound / faulted | Refused with no flag/marker change; closed remains closed; no unbind/reset. |
| Reserve refused by embedded predicate | No new row, no map mutation, no eviction, no charge, no deposit created, no job/descriptor/process/native shell acquisition, no fork/CreateProcess; Unix/Windows executor returns existing pre-spawn failure with no custody ID; Session treats it as refused/spawn-failed per existing paths. |
| Ordinary (unbound/non-embedded) reserve | Identical to baseline, including capacity/report error text, eviction and `2*capacity` pressure. |
| Reclaimer startup failure | Existing pre-reserve refusal; no row. Binding/embedded state unchanged. |
| Deposit register checked failure | Sticky accounting fault; returned capability uncounted/fail-closed; admission and binding/view report unresolved/fault; no wrap. |
| Publication backend hook panic | Existing catch/retain paths publish `Failed`/quarantine/retained charged row; actual lease retained; no hidden cleanup; admission stays blocked until true disposal/recorded abandonment/process exit. |
| Publication internal unwind | `Publishing` state prevents decrement/cleanup, sets fault, lease owner remains forgotten by existing unwind contract; admission permanently fail-closed for this process; no fabricated row/owner/PID. |
| Late deposit after rollback | Counter keeps admission blocked before publication; claim sees MissingEntry; `retain_unexpected_owner` resurrects/inserts a charged `Retained` row before capability drop; admission remains blocked; duplicates each get charged rows. |
| Unused capability drop | Existing `AwaitingDeposit`/eviction-row cleanup, then checked decrement under map lock; reuse allowed only when no charged rows/capabilities/fault remain. |
| Disarm-time lease capability drop | Single Drop decrement under map lock; entry remains charged until terminal publication sets `Disposed`/removes; never a zero gap. |
| Shutdown | Closes admission atomically, cancels active controls, reports `Drained` only when no charged rows; retained/pending/fault remain unresolved; no automatic abandonment; Windows shutdown remains process-terminal; Unix per-instance. |
| Partial owner construction (future C/B) | If owner binding succeeds but a later fallible setup step fails, use the one B finish path on the retained executor; never recreate a facade or registry. A4 constructs no production owner. |

No automatic recovery clears a fault, retained owner, quarantine, closed registry or capability fence; only existing explicit disposal/abandonment (where applicable) or process exit ends it. No new report is created for the fence; B's view reports count/fault without inventing IDs.

## 11. Deterministic test design

### Custody unit tests (`ai/src/exec/custody/tests/`, fake backend)

Add test-only one-shot barrier hooks (cfg(test), inert in production) and extend `FakeBackend` with a `gate_disarm` (same pattern as `gate_observe`/`gate_attempt`):

- **Reserve vs bind:** pause `bind_embedded` under the map lock before setting the flag; an old handle's `reserve` blocks on the map lock; release → bind succeeds and old reserve is refused as unbound with no row. Reverse order: pause old/bound `reserve` before acquiring the map lock (or after its precheck), complete bind, release → refusal with no map mutation/eviction. Loop both orders with `Barrier` to cover contention.
- **Two reservations:** hold one `reserve` after the embedded check/before insertion under the map lock; second blocks; release → exactly one success; loser leaves no row, no eviction, no report change. Include two bound clones and equal local `ExecutionId` with different `DispatchId` values.
- **Shutdown vs reserve/reserve vs bind:** barrier races analogous to existing `admission_closure_and_reservation_are_atomic_under_shutdown_race`; assert either reserve inserted before close and shutdown reports it, or refusal with no row and shutdown Drained; no lease/backend drop anomalies; bound core cannot bind after close.
- **Counter rollback/drop:** with an embedded-bound core, reserve → `deposit_handle` → `cancel_no_spawn` (empty rollback removes row) → admission refused while capability alive; drop unused → admission succeeds. Repeat with clone; hold one clone past rollback, deliver the other after rollback (late deposit). Assert admission refused at every point before publication, retained charged row after, still refused after drops; after disposal of a normal `Reclaimed` flow reuse succeeds.
- **Publication vs rollback / last publisher:** use `gate_disarm` on a lease and the MissingEntry path: rollback removes row, worker starts `on_owned_drop` and pauses in disarm (entry absent, capability still counted); assert an embedded reservation is refused and sees no row/eviction; release → charged retained row inserted; assert admission still refused; assert no new row is lost and no second execution/charge is created. Existing `b3_rollback_racing_in_flight_deposit_cannot_remove_owner` remains green.
- **All charged states:** seed before binding: acknowledged/acked-evicted charged rows under report pressure (existing retained-charge fixture), Failed/OwnershipLost without live lease, UnknownAcquisition + disposed setup (`#[cfg(windows)]` fixture or core helper where available), retained-reader-only, synthetic duplicate rows sharing dispatch ID, `Depositing` gated row, clean unacknowledged report pressure at `2*capacity`. Bind and assert refusal, no new row, original rows/owners unchanged, no further eviction; ordinary unbound registry still has its existing behavior. For `Retained` rows that cannot be disposed, assert refusal persists through shutdown; for reclaimable rows assert reuse only after `owner == Disposed`/removal and no capability.
- **Disposal vs retry:** concurrent reserve threads during settle/abandon as in `retained_charge_survives_report_eviction_and_concurrent_admission`; once bound, only true release (not acknowledgement) admits the next reserve.
- **Duplicate late deposits / count correctness:** multiple clones, concurrent `on_owned_drop`, repeated missing-entry retention; assert count never underflows, duplicate rows remain charged, and admission refusal is independent of dispatch-ID dedup (`by_dispatch` only maps one ID; scan covers synthetic rows).
- **Panic/poison/checked accounting:** inject publication panic before MissingEntry insertion via a cfg(test) hook; catch unwind; assert the consumed capability does not decrement (fence stays closed/fault), admission refuses, no row fabricated; test forced fault flag makes bind/admission/view fail closed; ordinary registry tests still pass; poison a map/entry mutex via panic in a test hook and verify recovery does not admit while charged.

### Native process-creation counters and integration (`ai/tests/se3_a_admission.rs`, per platform)

Add feature-gated (`test-support`, doc-hidden, absent in production build) counters:

- Unix: `Unix` atomic `FORK_ATTEMPTS` incremented immediately before `libc::fork()` in `execute_process_inner` (alongside existing macOS test hook), with read/reset helpers under `gev_ai::exec::unix::test_support`. Count attempts, not successes; production compile without `test-support` has no counter.
- Windows: atomic `PROCESS_CREATION_ATTEMPTS` incremented immediately before the `CreateProcessW` call in `supervision.rs` under `test-support`, exposed through a doc-hidden `gev_ai::exec::windows_shell::test_support` read/reset API. Count attempts, not just captured successes.

Native tests run in isolated **subprocesses** (helper mode of the test binary, with an outer watchdog, matching `se2h2_unix`/Windows subprocess patterns) so the Windows process anchor and process-global counters are never poisoned for other tests and no `--test-threads=1` workaround is used for ordinary tests:

1. Unix native: bind an executor/registry; first execution runs a shell builtin loop waiting on a release marker file (writes a ready marker; no sleep guessing). Wait bounded for ready file/process. While held: a second `execute` (different dispatch ID, optionally same `ExecutionId`) returns pre-spawn failure; assert `fork_attempts` unchanged (first made 1, second 0 delta), no second marker, `resources()` still exactly one charged row, second dispatch lookup absent. Release; wait for reclamation/disposal; a later execution succeeds and increments forks by one. Include a separate probe where the first reservation is rolled back while its deposit capability is held (native path where possible) and assert fork count stays zero on refusal.
2. Windows native: bind `WindowsShellExecutor::for_embedded_host`; first execution runs a command that writes a ready marker and waits on a release file (use existing verified Bash/pwsh transport), wait bounded for ready; second `execute` returns `SpawnFailed` with embedded refusal; assert `process_creation_attempts` delta zero, no second marker, resources one charged row, no second dispatch row. Release/finish, wait disposal, later execution succeeds and increments creation count. In the same helper, test old `WindowsShellExecutor::new()` and a recreated facade are refused after binding, second `for_embedded_host` is refused, and shutdown through one handle closes the shared core. (Run in separate child modes so each starts unbound.)
3. Linux/macOS/Windows two-Session test: two `Session`s attach clones of the same embedded executor Arc, each locally mints `ExecutionId(1)` from its first shell reply (A baseline uses the existing approval transition; B rewrites this test to direct dispatch). Complete the first into a blocking command; when ready, start the second through its single dispatch transition; assert second is refused before worker/native creation, native counter unchanged, first remains the only charged owner; after first settles, a new execution is allowed. Keep the test’s provider stub blocking/threaded as in `ai/tests/support/se1_shell_harness.rs` and assert stub dropped connections are zero where applicable.
4. Existing suites remain unchanged and must pass in parallel: `se1_shell_*`, `se2a3_unix`, `se2h2_unix`, `se2h3b_linux`, `se2h3b_macos`, `se2b3_windows`, custody unit groups, Windows unit groups. No production native mechanism is edited.

## 12. Platform verification requirements (implementation verification)

- **All targets:** `cargo test --locked --manifest-path ai/Cargo.toml --lib exec::custody`; `cargo test --locked --manifest-path ai/Cargo.toml --all-targets`; `cargo check --locked --manifest-path ai/Cargo.toml --lib` **without `test-support`** (proves counters/hooks absent); equivalent `cli` test/check with the new module; `cargo test --locked --manifest-path cli/Cargo.toml --all`; production launcher/descriptor checks unchanged.
- **Linux:** native `se3_a_admission` subprocess test (fork counter, refusal before fork); existing `se2a3_unix`, `se2h2_unix`, `se2h3b_linux`, `se1_shell_*`; descriptor/group cleanup preserved; no new Unix resource policy or monitor.
- **macOS (Apple Silicon and Intel):** same Unix tests on both architectures; `se2h3b_macos` (Darwin bound/descriptor proof), `se2a3_unix`, `se2h2_unix` (`--test-threads=1` only for the existing global-seam suite as documented), production check without test hooks; do not infer one architecture from the other.
- **Windows:** native subprocess anchor test (old/recreated/new-binding refusal, no `CreateProcessW` on refusal, shutdown sharing), `se2b3_windows`, Windows unit groups (`exec::windows::tests::*` incl. ownership/prelaunch/joint/registered/stability/transport/resources), `cargo check --lib` without `test-support`; do not infer interactive console compatibility. The baseline `native_powershell7_fidelity_unicode_multiline_and_utf8_output` failure must be resolved/confirmed green in the final full CI run before implementation starts.
- **CI:** milestone verification uses the existing full `test.yml` scope at the exact revision; targeted `unix-dev`/`h3b-macos-verify` lanes are supplementary, not acceptance. Record exact revision, commands, per-job results, and any unrun/cancelled legs; do not repeat full CI while iterating. Release packaging re-run only after acceptance per existing process.

## 13. Regression risks and explicit exclusions

**Risks to guard**

- Changing `reserve` ordering could alter ordinary error precedence or report eviction pressure. Keep the embedded predicate under `if map.embedded_bound` only; preserve existing ordinary order/text; run all custody tests in default parallel mode.
- Bound-marker copying could accidentally make old handles bound. `Clone` copies a default-false field; `bind_embedded` returns a new clone; Windows `OnceLock` stores only unbound handles; test old/recreated facades explicitly.
- Dropping capabilities from leases during disarm can double-decrement or miss counts. Keep one Drop path, preserve map→entry order, add publication state, test both Unix and Windows disarm fixtures and fake backend gates.
- Fault/inconsistency paths can turn ordinary behavior into a wedged registry or panic. Fault is consulted only by embedded binding/admission/read-only view; ordinary admission remains as baseline; no panic under locks; poison recovery retained.
- Test hooks can leak into production or perturb parallel tests. Gate new counters with `test-support`, check production compile without it, and isolate global-anchor/global-counter tests in watchdog-bounded subprocesses.
- Unix per-instance binding could be bypassed by a second `UnixShellExecutor::new()` in the same process. Enforce one construction site in private `embedded.rs`; add a source-level CLI pin/test; do not add a process-global Unix registry that changes existing semantics.

**Explicit exclusions**

No host enablement or production owner construction in A; no Session direct-dispatch/approval removal (B); no shutdown/exit-3/retirement reporting (B); no logging-default/production sink/recording/spill work (D); no launch-reachability/credential/terminal/spawn-gate work (C1); no daemon or editor integration; no approval cards/prompts/APIs/consent; no new logger or logging subsystem; no resource-policy change, Unix monitoring/enforcement, or Windows native mechanism change; no second custody entry/charge/lease/report; no registry replacement, downcast, public owner clone, per-turn executor factory or second execution loop; no automatic abandonment/unbind; no daemon v9; no new dependencies or production config switches.

## 14. Exact acceptance criteria for independent review

1. **A1 binding:** `embedded_bound` is sticky under the map lock; per-handle marker is immutable and inherited only by clones of a bound handle; unbound/old handles and recreated Windows facades are refused after binding; second bind, bind-after-close and bind-with-fault are refused; Windows `OnceLock` anchor remains unbound and shared; Unix binding is per shared registry instance and the CLI has one construction site. No unbind/reset API.
2. **A2 admission:** the embedded predicate runs inside the existing reservation map critical section before eviction, insertion, new charge or native/process acquisition; it refuses on unbound caller, any `charged()` entry (including hidden/acknowledged/evicted/retained/unknown/exception duplicate), any live deposit authority, or accounting fault; refusal leaves the map/reports unchanged; insertion is the success linearization; ordinary registry behavior, capacity 64, report 2× limit, eviction, shutdown, abandonment and retention are unchanged and tested.
3. **A3 fence:** one registry-local checked capability count includes original and cloned `CustodyDeposit`s, increments before exposure without a map lock on the post-fork path, decrements exactly once under the map lock after entry cleanup/unused drop, and publication completes before a consumed capability's Drop decrement; late missing-entry publication inserts a charged row before decrement; early disarm drops are proven safe by the charged entry; publication unwind keeps the fence closed/faulted rather than releasing it; overflow/underflow/poison paths fail closed; no new charge/lease/report; rollback and ordinary tests preserved; read-only count/fault available to B and `Err` is never treated as clean.
4. **Facades/views:** Unix `resources()`/pending view and `exec` re-exports exist; Windows `resources()`/pending view and existing exports preserved; `for_embedded_host()` on both facades uses the existing core (Windows anchor, Unix one instance); `ShellExecutor` trait unchanged; no downcast.
5. **A4 owner:** private non-`Clone` `cli/src/embedded.rs` holds the concrete `Arc<PlatformExecutor>` and the single `Driver`; the attached `Arc<dyn ShellExecutor>` is a clone of the same Arc (no second executor/registry/factory); Session/Driver never escape; no decision/approval API, downcast, replacement or second loop; platform differences are limited to alias/constructor; A leaves production ask/daemon behavior and host enablement unchanged; unsupported targets refuse.
6. **Tests/evidence:** barriers cover bind/reserve, reserve/reserve, bind/close, rollback/publication/drop, disposal/retry, duplicate late deposits, publication panic, poisoning and all charged states; native process-creation counters prove zero fork/CreateProcess on refusal on Unix and Windows; two Sessions with equal local `ExecutionId` are refused before a second native creation; anchor/global-counter tests run in isolated subprocesses; ordinary tests pass in default parallel mode; production builds compile without `test-support`.
7. **Verification:** exact revision, per-platform Linux/macOS ARM64+Intel/Windows results, commands and counts recorded; no cancelled/unrun leg claimed as passed; final baseline CI green before the implementation branch is created; no accepted SE2-H native mechanism modified; no excluded scope entered.

## Task record — original prompt

```text
Task: SE3-A design and implementation planning.

Use maximum reasoning effort.

Follow Flowork.

Do not implement code yet. This task produces the source-validated SE3-A implementation plan.

**Baseline**

Final SE2-H closeout:
76a5d916f134d12f35149986f4d84b3421c37b2a

Branch: feat/se2-host-safety

Authoritative design document:
C:/Users/ncode/scripts/gev-docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md

Read the complete Section A, relevant Session and lifecycle sections, MAP.md, and the current authoritative SE0, SE2-H and SE2-H closeout references.

Check whether final SE2-H CI and release packaging have passed before proposing an implementation branch. If either is still pending, do not branch yet.

### Owner policy amendments

The previous one-shot command approval policy has been removed.

- Explicit effective SHELL capability enablement authorizes autonomous shell execution.
- No approval cards, confirmation prompts, approval APIs or per-command consent.
- Agentic invocations with effective NEED or SHELL capabilities log by default.
- Ordinary question-and-answer invocations and generation-only routes do not log by default.
- Explicit logging overrides remain supported.

These amendments govern the original plan wherever its language conflicts with them.

### SE3-A objective

Establish one process-owned embedded executor and race-free single-shell-execution admission.

The invariant:

Within one embedded gev process, no second shell execution may be admitted until the previous execution's ownership is demonstrably settled.

Preserve the existing general registry behavior, capacity, retention, platform execution and custody contracts.

### Investigate and design four substeps

**A1 — Registry binding**

Inspect the concrete Windows and Unix registry/facade architecture.

Design an opt-in, sticky embedded binding that cannot be bypassed by old handles, clones or recreated facades.

Verify Windows OnceLock anchoring and Unix registry instance ownership.

**A2 — Atomic admission**

Enforce the embedded one-live-execution rule inside the existing reservation critical section.

The check must cover every charged ownership state, including hidden, acknowledged, evicted, retained, unknown and exceptional duplicate ownership.

Refusal must happen before eviction, new custody charge, native resource acquisition or process creation.

Preserve ordinary unbound registry semantics and existing capacity/report limits.

**A3 — Deposit authority accounting**

Analyze the outstanding CustodyDeposit capability lifecycle in detail.

The existing proposal uses a registry-local atomic counter covering original capabilities and clones, incremented before exposure and decremented under the map lock after publication or unused drop.

Prove or reject this design.

Analyze:
- Atomic ordering and visibility relative to the registry map lock.
- Clone registration and Drop behavior.
- Publication versus rollback.
- Duplicate late deposits.
- Panic and poisoning behavior.
- Checked increment/decrement and inconsistency handling.
- Lock ordering and deadlock possibilities.
- Whether the last publisher can disappear while a new reservation incorrectly observes zero.
- Whether a failed publisher can permanently prevent reuse.

Do not introduce a second custody system, additional charge, lease or report.

**A4 — Embedded owner**

Inspect `cli/src/ask.rs`, `cli/src/session_driver.rs`, the platform executor facades and Session attachment APIs.

Validate the proposed private `cli/src/embedded.rs` owner.

It should retain the concrete platform executor and attach a clone of the same Arc as `Arc<dyn ShellExecutor>`.

It should retain the current Session driver and serialize agent decisions, cancellation, replacement and retirement.

No second execution loop, executor factory per turn, public owner clone, registry replacement or downcasting.

Preserve Windows and Unix differences without duplicating ownership.

### Required deliverable

Produce one actionable SE3-A implementation plan with:

1. Exact source integration points and existing behavior.
2. A1–A4 dependency graph and recommended implementation order.
3. Proposed minimal API and state changes.
4. Lock ordering and linearization points.
5. Failure, rollback and recovery semantics.
6. Deterministic test design, including barrier placement and native process-creation counters.
7. Windows, Linux and macOS verification requirements.
8. Regression risks and explicit exclusions.
9. Exact acceptance criteria for independent review.

Distinguish existing functionality from genuinely missing work. Do not duplicate existing mechanisms.

### Constraints

- No production code changes.
- No host enablement.
- No daemon or editor integration.
- No resource-policy changes or Unix resource monitoring.
- No approval machinery.
- No changes to accepted SE2-H native mechanisms.
- No new logging subsystem.
- Do not broaden this into SE3-B, C or D implementation.

If the proposed registry design has a correctness flaw, identify it and provide a smaller alternative before recommending implementation.

The goal is a plan Pi can implement in small, independently verifiable steps, not a speculative architecture document.
```
