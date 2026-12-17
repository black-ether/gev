# fix — SE1 corrective implementation

## Report

- Outcome: done locally; SE1 awaiting independent re-evaluation, not accepted.
- Agent: Coder S (Hermes, coder-s profile).
- Started: 2026-12-17 13:57 +0800 CST.
- Completed: 2026-12-17 14:48 +0800 CST.
- Tested revision: working tree on `shell-execution` at `238d9e6f0b4624cc8f66de07789fcb6f3080f9ea` (evaluated implementation `9a4a12dcb88b41bb2673f4d83ccee021565cdc49` corrected in one commit).
- What changed: corrected B1–B5 and required non-blocking corrections without redesign/execution enablement; files touched: `ai/src/ailog.rs`, `ai/src/exec/collector.rs`, `ai/src/exec/mock.rs`, `ai/src/exec/mod.rs`, `ai/src/session.rs`, `ai/tests/se1_shell.rs`, `cli/src/prepare.rs`, new `ai/tests/se1_collector_memory.rs`, new `ai/tests/se1_collector_perf.rs`.
- How:
  - B1: `send()` refuses new turns while an execution is live with `Refusal::ExecutionActive` before mutating history/identity/budgets/receiver; `approve()` refuses and leaves handle/receiver/pending untouched while live; explicit cancel/reset/custody-transfer semantics preserved; pending approval cancel defined (`cancel_execution(pending_id)` consumes, records refused attempt, emits `ExecutionRefused`, continues turn); internal guard test constructs a live handle+pending entry and proves no overwrite.
  - B2: shared `SecretSet`/`redact_with`; collector-level streaming redaction across chunks and truncation seams (`collect_with_redaction`, longest-first, min length 4); Session wraps progress sinks in `StreamingRedactor`; executor diagnostics (`SpawnFailed`/`Uncertain`/`CleanupStatus::Failed`) and bounded observations scrubbed independently of logging; final observation gate scrubs all observations; truncated excerpt without `boundary_safe_redaction` fails closed with omitted marker; secrets never stored in model authority; no spill artifacts.
  - B3: logger `write_event` scrubs string values structurally before JSON serialization (keys/kinds/booleans/case/IDs preserved), payload sidecars scrub raw and JSON-escaped forms; short (<4) secrets ignored; tests cover quotes/backslash/newline/tab/short secrets and decoded + raw inspection.
  - B4: collector uses batched decoding and amortized tail maintenance; release measurements vs baseline under same machine: 256 KiB 0xFF 6.902 s → 11.05 ms; 1 MiB 0xFF 30.33 s → 35.35 ms; 1 MiB mixed 28.50 s → 37.96 ms; 256 KiB 0xFF 1-byte chunks 9.78 s → 18.72 ms; 256 KiB mixed 1-byte chunks 9.13 s → 22.74 ms; 10 MiB ASCII 126.9 ms → 120.5 ms. Regression test feeds ≥1 MiB invalid/mixed and 1-byte chunks with a relaxed non-brittle bound.
  - B5: separate raw capture (`raw_bytes_observed`) from sanitised UTF-8 observation (`sanitised_bytes_produced`, `retained_bytes`, `omitted_bytes`, line counts); invariant produced = retained + omitted enforced and tested for invalid UTF-8 expansion, ANSI removal, redaction, truncation, head/tail overlap; notices/records name units.
  - Additional: fixed the three SE1-introduced Clippy warnings (collapsible_if, bool_assert_comparison, len_zero); Session owns `execution_id`/`timeout_clamped` and re-enforces `OutputLimits` at replacement boundary; executor pinned in pending approval; `ShellExecutor` trait docs state cancellation/timeout/reclamation/redaction/output-bound/identity obligations; custom Debug/approval projection hide env maps; pending approval cancellation defined; `gev -c` generation-only enforced; unwired hosts refuse unsupported execution; credential exclusion enumerated-list ruling documented (production host population required before enablement).
- Verification:
  - Hana's original probe files were not available locally (user-confirmed); reconstructed minimal probes from `SE1-EVALUATION-HANA.md` §4 were run pre-fix and failed, permanent regressions now pass. No claim of running Hana's original files.
  - `cargo test` in `ai/`: exit 0; lib 357, ai_client 11, ai_host_proof 5, ai_real_provider 2, ai_session 16, ai_stored 3, c1_downgrade_gate 1, se1_collector_memory 1, se1_collector_perf 0 (1 ignored), se1_shell 29, doc 0 (425 passed, 0 failed, 1 ignored).
  - `cargo test --release --test se1_collector_perf -- --ignored --nocapture`: exit 0; measurements above; test binary total 0.26 s.
  - `cargo test --test se1_collector_memory -- --nocapture`: exit 0; 10 MiB stream internally estimated peak 104,448 B; actual allocator peak delta 148,992 B (reported separately).
  - `cargo check --workspace --all-targets`: exit 0.
  - Clippy comparison vs established Windows baseline: `gev-ai (lib)` 33 → 32 warnings; `gev-ai (lib test)` 39 → 37; integration `se1_shell` 1 → 0; zero new diagnostics; 30 inherited diagnostics untouched (context/profile/config/etc. remain).
  - `git diff --stat` vs baseline: 7 modified files (+2134/−285) + 2 new test files; no `Cargo.toml`/`Cargo.lock`, no new dependencies, no `std::process` in `ai/src/exec/` or SE1 Session changes, no production subprocess execution.
- Idle docs-only tail (branch tip after tested code commit) has no production change.
- CI reference: run `49994842866` at `1bf1198e44db62358576ce4713f586286e6c109f` — queued/submitted, not polled (https://github.com/black-ether/gev/actions/runs/49994842866).
- Left over: CI final status pending (submitted, not polled); original Hana probe files unavailable; non-blocking disposition register below keeps deferred items explicit.
- Disposition register (other non-blocking findings from `SE1-EVALUATION-HANA.md` §6/§8):
  - Clippy 3 SE1 warnings: fixed; inherited diagnostics untouched.
  - A-N1 cancel on pending id: fixed (defined semantics + test).
  - A-N2 executor result identity/clamp: fixed (Session normalizes + test).
  - A-N3 per-execution output bound: fixed (replacement-boundary `normalize_excerpt` + test).
  - A-N4 execution_start written in worker thread / no dedup: deferred, recording semantics unchanged (existing tests preserved).
  - A-N5 over-public recording/custody helpers: deferred (API reduction out of scope).
  - A-N6/B-N6 attachment pinning: fixed for approved/running execution (pinned in pending approval; live attach inert for approved execution); future preparations use latest attachment (documented).
  - A-N7 mock quirks: not applicable to production (test-support gated), unchanged.
  - A-N8 progress snapshots unattributable: deferred (protocol shape unchanged).
  - B-N1 unwired host kinds: policy rulings 3/4 applied — `gev -c` generation-only irrespective of shell capability; unwired hosts explicitly refuse unsupported execution; no production enablement; tests added.
  - B-N2 pre-insertion budget wastes crossing execution: deferred, existing behavior preserved.
  - B-N3 budget excludes request texts: deferred, A4 design unchanged.
  - D-B3/credential exclusion list-only: policy ruling 1 applied — enumerated `credential_vars` only, documented production host population requirement.
  - Debug over full env map: fixed for `PreparedExecRequest` and `ExecScope` (redacted Debug; approval JSON/Debug tests).
  - Executor-mutable prepared fields: partially addressed — identity/clamp/limits normalized and executor pinned; fields remain `pub` as SE2 contract (deferred API tightening).
  - Symlink retarget post-approval: deferred (existence re-checks only per spec amendment).
  - Minimal shell-init/supervisor env lists: deferred per J-1 filtered inheritance; credential exclusions applied last.
  - Logger API exactly-once/cross-kind guards: deferred (Session enforces; shared logger change kept narrow for B3).
  - Drop leaves turn record open: deferred (pre-existing lifecycle semantics; execution_end still written).
  - Turn-effective record omits `shell`: deferred (not required by corrective slice).
  - Collector sanitiser edge semantics unpinned: deferred (existing sanitisation behavior preserved).
  - Self-accounted memory undercount: reported separately (actual vs estimated above); bound real.
  - Pre-existing CLI flake / fmt diff: untouched; not caused by SE1.
  - Collector types could be `pub(crate)`: deferred.

## Original prompt

SE1-C1 — Corrective Implementation

Authority: SE0-FINAL-AMENDED-SPECIFICATION.md; original SE1 assignment and final contract clarifications; SE1-EVALUATION-HANA.md; Hana's independent reproduction probes.

Evaluated implementation: `9a4a12dcb88b41bb2673f4d83ccee021565cdc49`.

Verify the current branch and revision before editing.

SE1 received NOT-YET. The architectural direction is accepted; this assignment corrects implementation defects without redesigning the subsystem.

Mandatory corrections: B1 session lifecycle and worker ownership; B2 observation privacy; B3 recording integrity; B4 collector performance; B5 exact output accounting. Additional corrections: fix three SE1-introduced Clippy warnings; define cancellation of pending approval IDs; Session owns execution identity and timeout-clamp metadata; enforce/document per-execution output limits at replacement boundary; prevent executor attachment changes from altering approved execution; document executor cancellation/timeout/reclamation obligations; ensure env maps cannot leak through Debug/approval; report actual collector memory separately. Keep other non-blocking findings in explicit disposition register.

Policy rulings: (1) credential exclusion enumerated names not wildcards, production host population required before enablement; (2) preserve intentional user dev environments; (3) preserve gev -c generation-only; (4) unwired hosts explicitly refuse unsupported execution, no production enablement; (5) new turns refused during active execution.

Verification: run Hana's original probes; add permanent regression tests for all five blockers; targeted tests then regression suites and downstream compilation; compare Clippy baseline; record exact test counts, exit codes, tested revision, performance measurements, CI reference; submit CI without prolonged polling.

Constraints: no production subprocess execution; no new dependencies; no SE1-F/SE2/daemon/editor execution; no alternative executor strategy; no unrelated refactoring or repo-wide lint cleanup; preserve NEED and logging-off behavior; PowerPath on hold.

Completion: commit corrective implementation; update Flowork task record; return blocker-by-blocker resolution report; mark SE1 awaiting independent re-evaluation, not accepted; do not proceed to next milestone.

## Requirements checklist

- [x] B1 send refused while live; approve defensive guard; explicit cancel/reset/custody preserved; both Hana B1 forms reproduced as permanent regressions.
- [x] B2 secret scrubbing in observations, provider requests, progress snapshots, executor diagnostics; logging on/off, chunkings, overlapping, seams, fail-closed truncated excerpts tested.
- [x] B3 structural field scrubbing before JSON serialization; payload escaped forms; short-secret guard; raw+decoded tests.
- [x] B4 batched/amortized collector; ≥1 MiB invalid/mixed/small-chunk tests; release before/after measurements recorded.
- [x] B5 raw vs sanitised accounting; invariant produced=retained+omitted; notices/records units tested.
- [x] Three SE1 Clippy warnings fixed; inherited diagnostics untouched.
- [x] Pending approval cancellation defined and tested.
- [x] Session-owned identity/clamp/output-limit normalization tested.
- [x] Executor pinned at approval; attachment changes cannot alter approved execution.
- [x] ShellExecutor obligations documented (cancel/timeout/reclaim/redaction/output bounds/identity).
- [x] Env Debug/approval leak prevention tested.
- [x] Actual collector memory measured separately from internal estimate.
- [x] Disposition register for all other non-blocking findings.
- [x] Policy rulings applied (credential list-only; dev env; gev -c generation-only; unwired host refusal; send refusal).
- [x] Targeted + full suites + workspace check + Clippy comparison + CI submitted (reference appended after push).
