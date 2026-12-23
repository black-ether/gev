# evl — SE3-A embedded admission

- Agent: Ether
- Started: 2026-12-23 15:28:41 +0800
- Completed: 2026-12-23 15:41:57 +0800
- Evaluated revision: `0215236eda7fa2d3520802185ad2954fa8098648` (branch `feat/se3-a-embedded-admission`, single commit on accepted baseline `c87bd0d`)
- Baseline: `c87bd0d`

## Original prompt

Independently evaluate SE3-A on `feat/se3-a-embedded-admission`. Follow Flowork.

Accepted baseline: `c87bd0d`.

Evaluate the exact submitted implementation revision. Identify and record its SHA before beginning.

Use:
- `docs/SE3-A-IMPLEMENTATION-PLAN.md`
- Section A of `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md`
- Pi's implementation record.

Review the actual production diff, not merely the implementation report or passing tests.

Prioritize:

1. Sticky registry binding, handle authorization and Windows process-anchor identity.
2. Atomic admission under the existing reservation lock, including shutdown, charged ownership, eviction and exceptional states.
3. Deposit authority accounting across registration, cloning, empty rollback, late publication, duplicate ownership, panic, poisoning and destruction. Establish whether any premature admission interval exists.
4. Lock ordering, memory ordering, checked accounting and post-fork safety.
5. Concrete executor ownership, trait-object identity and absence of production attachment.
6. Preservation of ordinary registry behavior and accepted native settlement mechanisms.
7. Test adequacy, particularly whether deterministic fixtures establish the claimed invariants rather than merely exercise them.

Run focused Linux custody and native admission tests independently. Investigate the reported WSL failure in `grace_window_foreign_reap_stops_before_kill` against the baseline if reproducible. Do not classify it as pre-existing without evidence.

Use focused native macOS verification on both architectures where required. Review Windows-specific behavior and distinguish independently verified evidence from Pi's native results.

Do not modify production code, expand SE3-A, dispatch full cross-platform CI or begin SE3-B.

Produce one evaluation record with an Accept or Not-yet verdict, concrete findings, exact revision, verification evidence and remaining limitations. Commit and push the evaluation record only.

## Current report

## Current report

- Outcome: done — **Verdict: ACCEPT** at the exact evaluated revision `0215236eda7fa2d3520802185ad2954fa8098648`. No production-code defect was found in priorities 1–6. All findings below are test-evidence or test-harness items (non-blocking observations O1–O5) plus stated limitations; none opens a premature admission interval. Pi's implementation record is accurate on production behavior; one checklist claim is overstated (O2).
- What changed: nothing in production code (evaluation only). This record is the sole commit.

### Production review (diff `c87bd0d..0215236`, read in full)

1. **Binding / handle authorization / Windows anchor — PASS.** `RegistryMap.embedded_bound` is set only in `bind_embedded` under the map lock (`custody.rs:1137-1162`), never cleared, no unbind/reset API exists. `bind_embedded` takes `&self`, does not mutate the caller's handle, and returns a new handle with `caller_bound=true`; `Clone` copies the marker, so clones of the original stay unbound and clones of the bound handle stay bound. Second bind is refused via both vectors (bound handle: `caller_bound` check; any other handle: `map.embedded_bound` check); bind on a closed core is refused, and bind vs shutdown are serialized because `shutdown` stores `closed` under the same map lock (`custody.rs:1453-1456`), all accesses `SeqCst`. Windows: the baseline function-local `OnceLock` in `WindowsOwnershipRegistry::new` was hoisted unchanged to module-level `anchored_core()` (`windows/registry.rs:19-25`); `new()` and `for_embedded_host()` clone from that one static, the anchor itself stays unbound, and production construction funnels through `WindowsShellExecutor::new`/`for_embedded_host` only (separate cores exist only in `#[cfg(test)]` fixtures). Unix: binding is per shared registry instance (`unix.rs:1126-1140`, `unix_shell.rs:572-576`); a separately constructed `UnixShellExecutor::new()` core is unaffected, exactly the plan's accepted residual, fenced by the single CLI construction site (priority 5).
2. **Atomic admission — PASS.** In `reserve`, the embedded predicate (unbound caller, accounting fault, `active != 0` via the unchanged `EntryState::charged()` scan over *all* map entries, `deposit_authorities != 0`) is evaluated under the existing map lock, after the closed re-check and before duplicate/capacity/eviction/insertion (`custody.rs:1261-1311`). Refusal mutates nothing. Insertion remains the success linearization; shutdown's closed store under the same lock orders bind/reserve/shutdown. The only reordering for ordinary registries is computing the existing `active` scan earlier inside the same critical section — no mutation, error text and precedence preserved. Note (informational): `ensure_reclaimer()` runs before the embedded predicate, as at baseline, so a refused embedded admission may have started the once-per-core reclaimer thread; it creates no charge, row, job or process and opens no admission interval (plan §5 explicitly treats reclaimer startup this way).
3. **Deposit authority accounting — PASS; no premature admission interval found.** One registry-local `AtomicUsize` + sticky `AtomicBool` fault on `RegistryInner`. `register(&mut self)` increments the registry counter (checked `try_update`, `SeqCst`) before the handle is exposed, in both `deposit_handle` and `Clone`; it takes only the existing entry lock plus atomics — no new lock and no map lock on the post-fork path, preserving the baseline post-fork discipline. First-link safety: a first capability can only come from a reservation whose charged row is already in the map; a clone requires a live borrowed source, so the count cannot pass through zero while a capability exists. `Drop` decrements exactly once, under map→entry (baseline lock order), after the per-entry `live_deposit_handles` cleanup / `AwaitingDeposit` clear / evicted-row removal; uncounted (checked-failure) handles do not decrement. `DepositPublish::{Unused,Publishing,Published}`: `on_owned_drop` sets `Publishing` before `finish_unwound` and `Published` after; a Drop during `Publishing` sets the sticky fault and returns without locks, decrement or cleanup — publication unwind fails closed permanently. Late publication: `claim_in_flight_deposit` (map→entry) and the MissingEntry `retain_unexpected_owner` insertion complete before the consumed capability's implicit Drop decrement, so a charged row exists before the fence can fall. Early disarm-time lease drops are covered by the still-charged entry, as the plan's corrected rule requires. Empty rollback semantics unchanged (`rollback_if_empty` untouched); a live capability surviving rollback blocks admission by count alone until dropped or published. Checked failures set the fault and never wrap; the fault is consulted only by binding, embedded admission and `pending_deposit_authorities()` (`Err`, never zero) — ordinary unbound admission does not consult it, so ordinary behavior cannot be wedged by it. Poisoning: map/entry locks keep the baseline `into_inner()` recovery; atomics are unpoisonable; Drop during unwind cannot panic.
4. **Lock / memory ordering — PASS.** No new lock anywhere. Orders preserved: reserve/bind map→entry; Drop map→entry; register entry-only + `SeqCst` atomics; admission reads the counter/fault under the map lock while Drop's decrement also holds it, so read/decrement cannot interleave. `try_update` checked add/sub on both the registry counter and the per-entry count.
5. **Concrete ownership / trait identity / no production attachment — PASS (by inspection).** `cli/src/embedded.rs` is a private module (`mod embedded;`, no `pub`), non-Clone, no Deref/accessor/downcast: it retains `Arc<PlatformExecutor>`, coerces a clone of that same `Arc` to `Arc<dyn ShellExecutor>` (`embedded.rs:41-46`) and attaches it via the new minimal `Driver::attach_shell_executor` forwarding. Verified by search: `EmbeddedOwner::new` is constructed nowhere outside its own unit test; no production route (ask/prepare/command/daemon) attaches it in SE3-A. Unsupported targets refuse. `attach_exec_scope` forwarding is added but unused (`#[allow(dead_code)]`), within the plan's stated delta.
6. **Ordinary behavior / native settlement preservation — PASS.** No native settlement, supervision, transport or settlement-mechanism file is modified: the Unix diff is a `test-support`-gated fork counter plus wrapper views; the Windows diff is the anchor hoist, facade constructors/views and a `test-support`-gated counter placed as the first statement inside the sole custody-path `acquire_process` closure, immediately before `CreateProcessW` (`supervision.rs:557`), with reserve strictly before job creation and process creation, so a refusal yields counter delta zero, no job, no process. Scope note: that counter is a reservation-path counter — the unrelated `ai::launch` `CreateProcessW` site never passes through custody and is outside SE3-A's claim. `ShellExecutor` trait unchanged; `exec` re-exports `ResourceState`/`ResourceStatus` as planned.

### Non-blocking observations (test evidence / harness)

- **O1 (Medium, test harness).** The publication-panic seam `PUBLICATION_PANIC_ID` (`custody.rs:3052,3116-3124`) is a single global keyed by `CustodyId` only, not by registry. `CustodyId` is per-registry (every registry's first reservation is id 1, the id the test arms), and custody unit tests run in parallel in one process, so a concurrent test hitting the MissingEntry path for its own id 1 could steal the armed panic (loud failure, not a silent pass) or leave the arming test unexercised. This does not meet plan §13's "hooks must not perturb parallel tests" structurally. The gate seams beside it are correctly keyed by `Arc::as_ptr(inner)`. Correction (key the panic seam by `(inner ptr, id)`) is a test-only follow-up; the suite passed in every run observed here (Linux local, unix-dev Ubuntu + both macOS legs, Pi's Windows run).
- **O2 (Medium, overstated checklist claim).** Pi's record ticks "all charged states", but `se3_a_embedded_admission_refuses_every_charged_state…` seeds only Running, Failed-with-Disposed-owner, evicted+acknowledged Retained, Depositing and OwnershipLost; UnknownAcquisition is `#[cfg(windows)]`-only (`lifecycle.rs:937`). Not seeded: Cleaning, Unresolved, Reclaimer, Quarantined, Disposing, AwaitingDeposit, retained-reader-only, acknowledged-not-evicted, barrier-released-but-owned (hidden from `outstanding()`), and a pre-bind synthetic duplicate sharing a dispatch ID. Production risk is bounded — admission reuses the unchanged `charged()` over every entry, verified above — but §14.6's literal coverage is not met and the record should not claim it is. One sub-case (clean report pressure at 2×capacity) asserts the *ordinary* report-capacity refusal, not the embedded predicate, and must not be cited as embedded evidence.
- **O3 (Medium, race determinism).** The strongest races *are* deterministic: bind-first (gate inside `bind_embedded`'s map lock), reserve-vs-reserve exactly-one (gate after the predicate, before insertion, equal `ExecutionId(1)`/distinct dispatch), and publication-vs-rollback last-publisher (fake-backend disarm gate parked in the MissingEntry window, asserting empty resources + `Ok(1)` + refusal, then the charged retained row). By contrast shutdown-vs-reserve and shutdown-vs-bind are start-line barrier races asserting a disjunction, with `sleep(10ms)` "is blocked" assertions that also pass if the contender was never scheduled; bind-vs-reserve reverse order parks reserve *before* the map lock only. Shutdown linearization therefore rests on those disjunctions plus the lock inspection in (1)/(2), not on a gated in-section race.
- **O4 (Low).** Duplicate late deposits are exercised sequentially (counts asserted `Ok(1)` then `Ok(0)`, both charged rows present) but never as concurrent `on_owned_drop` calls; no concurrent disposal-vs-retry race on a bound core; the poison test manufactures poison by locking internals directly and does not cover `CustodyDeposit::Drop` or `bind_embedded` under poison; the native rollback-while-capability-held probe from plan §11 is absent (the interval is covered at unit level by the gated test in O3); checked-accounting tests tamper with the atomic directly and do not hit the clone-registration overflow path.
- **O5 (Low).** The CLI construction-site pin is a substring scan that exempts any file named `tests.rs` and cannot see alias/re-export construction or a direct `Session::attach_executor` call outside the owner; same-Arc trait identity (priority 5) is established by reading `embedded.rs:41-46`, not by any test — the owner unit test asserts only empty resources and `Ok(0)`. A tautological `assert_eq!(fifth_id, fifth_id)` sits in the new charged-state test (`lifecycle.rs:865`).

### Verification (independent, this evaluation)

- Exact revision identified before work: branch tip `0215236eda7fa2d3520802185ad2954fa8098648`, single commit on baseline `c87bd0d`; all runs below are at that revision unless stated.
- Linux (this VM, native): `cargo test --locked --manifest-path ai/Cargo.toml --lib exec::custody` — **47 passed, 0 failed** (cargo's own exit code, full output to file), matching Pi's Windows count.
- Linux: `cargo test --locked --manifest-path ai/Cargo.toml --features test-support --test se3_a_admission` — **3 passed, 0 failed** (native refusal-before-fork with zero counter delta and reuse after settlement; two Sessions with equal `ExecutionId(1)` refused before a second fork; helper). Fork counter is `test-support`-only.
- Linux: `cargo check --locked --manifest-path ai/Cargo.toml --lib` (no `test-support`) — exit 0, counters/hooks absent from the production build.
- Linux: CLI — construction-site pin test 1 passed; `embedded_owner_binds_views_are_clean_on_idle_driver` 1 passed.
- Linux regression: `cargo test --locked --manifest-path ai/Cargo.toml --test se2a3_unix` — **51 passed, 0 failed** at the evaluated revision.
- macOS both architectures + Ubuntu: focused `test.yml` lane `scope=unix-dev` run **51276966976** at headSha `0215236…` — **success on macos-15 (ARM), macos-15-intel and ubuntu-latest**; that lane runs the custody lib tests and the se2a1/se2a2/se2a3/se2h2 Unix suites on each leg. It does **not** include `se3_a_admission`, so the native admission test itself has no macOS run (limitation below). Full `scope=full` CI was not dispatched, per instruction.
- WSL grace-window report: **not reproduced, and not classified as pre-existing.** Pi reported `se2a3_unix` 50 passed / 1 failed (`grace_window_foreign_reap_stops_before_kill`) under parallel WSL load, passing 1/1 in isolation. Here (native Linux, not WSL): the full suite at the evaluated revision passed 51/51 with the grace test ok, the grace test passed 3/3 in isolation, and the same suite at baseline `c87bd0d` also passed 51/51 with the grace test ok. The test file is unchanged by SE3-A and the diff touches no supervision/grace code path (Unix diff: gated counter + registry wrapper only). Evidence therefore shows no link to SE3-A, but the WSL environment itself was not available here, so the WSL failure remains *unexplained*, not "pre-existing".
- Windows: **code-reviewed only** (priorities 1–3, 6 above, including a full `CreateProcessW` census). All Windows runtime evidence rests on Pi's native results in the implementation record (custody 47, `se3_a_admission` 4 including the anchor helper, ai all-targets and cli suites green); none of it was independently re-run here.

### Remaining limitations

- Windows runtime behavior unverified independently; macOS native admission test (`se3_a_admission`) unrun on macOS — macOS evidence is the custody/unit and Unix suites via unix-dev on both architectures.
- O1–O5 stand as follow-ups; O1 and O2 should be corrected in the test/record layer before the SE3-A evidence is cited as complete, but neither blocks B from building on the production mechanism.
- No full cross-platform CI at the exact revision (prohibited by this evaluation's instructions); milestone acceptance per repo rule still requires `scope=full` before consolidation/merge, which remains Jojo's dispatch.
- SE3-B/C/D/E untouched and unstarted, per instruction.

