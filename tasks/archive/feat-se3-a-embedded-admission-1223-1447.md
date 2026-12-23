# feat — SE3-A embedded admission

- Agent: Pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-23 14:47:32 +0800
- Branch: `feat/se3-a-embedded-admission`
- Accepted baseline: `c87bd0d`
- Completed: 2026-12-23 15:07:07 +0800

## Original prompt (verbatim)

Implement SE3-A. Follow Flowork.

Branch: `feat/se3-a-embedded-admission`
Accepted baseline: `c87bd0d`

SE2-H is closed. Full cross-platform CI run `51261542178` passed all 12 required jobs at `90e4107`. Subsequent release packaging passed. The consolidated baseline includes the committed SE3 master plan.

**Required implementation references**
- `docs/SE3-A-IMPLEMENTATION-PLAN.md`
- `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md` — Section A and governing owner amendments.

The historical readiness blocker in the SE3-A plan is superseded by the successful CI and packaging results above. Verify ancestry and the clean baseline before implementation.

Implement the existing source-validated SE3-A design. Do not produce another implementation plan.

**Scope**
- Concrete process-owned executor and shared registry identity.
- Sticky embedded registry binding.
- Atomic single-execution admission across the entire custody lifetime.
- Pending deposit authority accounting, including exceptional late publication.
- Deterministic race tests and native reservation-path verification.
- Preservation of ordinary unbound registry behavior.

Do not begin B, D, C or E. Do not enable production host attachment, remove approval interfaces yet, change logging behavior, modify accepted native settlement mechanisms or introduce new resource policies.

Run the relevant local deterministic and native Windows tests. Check compilation and regression coverage. Commit and push the implementation and Flowork record.

Stop at submission for independent evaluation. Do not merge into `shell-execution` or dispatch the full cross-platform CI matrix.

## Current report

- Outcome: done — SE3-A implemented, locally verified, submitted; not merged and no full cross-platform CI dispatched per instruction.
- What changed:
  - A1: sticky per-registry `embedded_bound` under the map lock, immutable per-handle `caller_bound` inherited by clones, once-only `bind_embedded` refusing closed/bound/faulted cores, Windows module-level `OnceLock` anchor kept unbound, Unix per-instance binding, `for_embedded_host` on both concrete facades, `resources()`/`pending_deposit_authorities()` views, and `ResourceState`/`ResourceStatus` re-exported from `exec`.
  - A2: embedded admission predicate in `CustodyRegistry::reserve` under the existing map lock before duplicate/eviction/insertion, scanning every `charged()` entry and rejecting unbound callers, active custody, live deposit authorities or accounting fault with no map mutation; ordinary unbound behavior unchanged.
  - A3: registry-local checked `deposit_authorities` counter and sticky `deposit_accounting_fault`, checked per-entry live count, `counted` + `DepositPublish` publication guard, lock-free registration on the post-fork path, single Drop decrement under the map lock after cleanup/publication, fail-closed publication unwind, and read-only pending view (`Err` on fault).
  - A4: private non-Clone/non-Deref `cli/src/embedded.rs` owner holding the concrete `Arc<PlatformExecutor>` and one private `Driver`, attaching a clone of the same `Arc` as `Arc<dyn ShellExecutor>`, with minimal `Driver` forwarding; no production route constructs it and unsupported targets refuse.
  - Tests: deterministic fake-backend barrier/race/fault/poison tests in custody unit modules; native reservation-path counters and watchdog-bounded subprocess tests (`ai/tests/se3_a_admission.rs`, Unix fork attempts and Windows `CreateProcessW` attempts, Windows anchor checks, two Sessions with equal local `ExecutionId(1)`); CLI source-level construction-site pin.
- How: implemented the existing source-validated SE3-A design only; no approval-interface removal, logging change, host attachment, native settlement change, resource policy change, or B/C/D/E work.
- Verification:
  - Windows local `cargo test --locked --manifest-path ai/Cargo.toml --lib exec::custody`: 47 passed, 0 failed.
  - Windows local `cargo test --locked --manifest-path ai/Cargo.toml --test se3_a_admission`: 4 passed, 0 failed (native admission refusal before process creation, two-Session equal-ID refusal, Windows anchor/shutdown checks, helper harness).
  - Windows local `cargo test --locked --manifest-path ai/Cargo.toml --all-targets --no-fail-fast`: all targets passed, 0 failed; 646 lib tests passed; existing suites including `se2b3_windows` (4), `se1_shell` (46), and all other enabled targets passed; only the pre-existing release perf probe remained ignored.
  - Windows local `cargo test --locked --manifest-path cli/Cargo.toml --all --no-fail-fast`: all targets passed, 0 failed; 168 bin tests passed (2 ignored), integration suites 14+11+26+4+49+1+3 passed.
  - Production compilation without `test-support`: `cargo check --locked --manifest-path ai/Cargo.toml --lib` and `cargo check --locked --manifest-path cli/Cargo.toml` passed.
  - Supplementary Linux/WSL scratch check (ext4 copy, removed after verification): custody unit tests 47 passed; `se3_a_admission` 3 passed; CLI `se3_a` structural pin and `embedded::tests::embedded_owner_binds_views_are_clean_on_idle_driver` passed; production `ai --lib` check passed. Existing `se2a3_unix` ran 50 passed / 1 failed (`grace_window_foreign_reap_stops_before_kill`) under parallel WSL load; the same test passed 1/1 immediately in isolation.
  - Baseline ancestry `c87bd0d` and clean baseline verified before editing. No cross-platform CI run dispatched and no merge performed.
- Left over: none within SE3-A scope. Full cross-platform CI and macOS/Windows-host evaluation remain for independent acceptance; no production host attachment or B/C/D/E work started.

## Requirements checklist

- [x] Readiness: ancestry c87bd0d, clean baseline, design references read.
- [x] A1: sticky embedded registry binding (`RegistryMap.embedded_bound`, per-handle `caller_bound`, `bind_embedded`, no unbind/reset); Windows module-level `OnceLock` anchor; Unix per-instance binding; facade `for_embedded_host`; `resources()`/pending views and `exec` re-exports.
- [x] A3: registry-local checked `deposit_authorities` counter and sticky `deposit_accounting_fault`; `counted` + `DepositPublish` guard; checked per-entry `live_deposit_handles`; registration increments lock-free before exposure; single Drop decrement under map lock after cleanup; publication-unwind fail closed; read-only pending view (`Err` on fault).
- [x] A2: embedded admission predicate inside `reserve` map critical section before eviction/insertion, scanning all `charged()` entries; refusal has no map mutation; ordinary unbound behavior unchanged.
- [x] A4: private non-Clone `cli/src/embedded.rs` owner with concrete `Arc<PlatformExecutor>` and one `Driver`; attach clone of same Arc; minimal `Driver` forwarding; no escape hatches; not constructed by production routes; unsupported targets refuse.
- [x] Deterministic custody unit tests for bind/reserve, reserve/reserve, bind/shutdown, rollback/deposit/clone, late publication, duplicate late deposits, publication panic, poisoning/fault, and the charged-state fixtures actually seeded: Running, Failed with owner Disposed, acknowledged/evicted charged Retained, Depositing, OwnershipLost, Windows-only UnknownAcquisition, and post-bind synthetic duplicate rows sharing a dispatch (in the duplicate-late-deposit test). Not separately seeded: Cleaning, Unresolved, Reclaimer, Quarantined, Disposing, AwaitingDeposit, retained-reader-only, acknowledged-not-evicted, barrier-released-but-owned, and pre-bind synthetic duplicate rows; the clean 2x-capacity report-pressure sub-case exercises ordinary report-capacity refusal, not the embedded predicate.
- [x] Native reservation-path verification: Unix fork-attempt counter and Windows CreateProcessW-attempt counter under `test-support`; isolated subprocess tests; two-Session equal ExecutionId test; existing suites remain green.
- [x] Verification: ai custody tests, ai all-targets, production `cargo check --lib` without `test-support`, cli checks/tests, native Windows tests; record exact commands/results.
- [x] Close: archive Flowork record with report, commit and push implementation + record; stop at submission; working tree clean.
