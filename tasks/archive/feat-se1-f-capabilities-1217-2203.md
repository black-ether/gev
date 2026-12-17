# SE1-F: Include capabilities in configuration freshness

## Report

- Outcome: done locally; awaiting independent evaluation. CI submitted against the implementation revision and recorded without prolonged polling.
- Agent: pi
- Started: 2026-12-17 22:03:46 +0800
- Completed: 2026-12-17 22:12:59 +0800
- Base revision: `5c807da8680c0f12518498976a5961dce53f63c9` (`shell-execution`; accepted SE1 `417337ad2e0ef5f2d8d20b71d6b0830d10c6e361` is an ancestor); working tree clean before edits.
- Implementation revision: `64d5ddd85a09c210deaf1c73a4e54e9a22357806`.
- Production diff:
  - `ai/src/client/config.rs`: added `FreshnessChange::CapabilitiesChanged`; extended shared `freshness_change` to compare effective `Capabilities` (both `need` and `shell`) after the existing model check; updated the comparison contract comment.
  - `cli/src/prepare.rs`: added the `CapabilitiesChanged` plain-words diagnostic in `freshness_change_text`; updated the pre-dispatch comment. Embedded CLI ask and `-c` both keep using `verify_fresh_before_dispatch`.
  - `tui/src/app/ai_panel/config.rs`: added capabilities to the named-profile freshness refusal filter and both editor diagnostics; updated the gate comment. The default-profile path already forwarded every shared `FreshnessChange` variant.
  - Comments in `cli/src/daemon.rs` updated only to keep the recheck contract accurate; the daemon already calls the shared `freshness_change` and retains configuration authority and the existing protocol.
- Changed behavior: a capability-only change between configuration resolution/preparation and the existing dispatch freshness check now refuses the stale preparation with zero provider dispatch. Both NEED and SHELL enabling/disabling are detected, including simultaneous changes. Equivalent effective configurations (omitted vs explicit default values) remain equal. Existing provider/model/endpoint/auth/credential comparisons, ordering and intentional exclusions (`system_prompt_extra`, `context_policy`, unrelated providers) are unchanged. Per-turn capability snapshots, redispatch loops, cancellation, and subsequent-turn resolution are untouched.
- Regression tests:
  - `ai/src/client/tests.rs`: all four single-capability transitions, both simultaneous directions, unchanged capabilities, and preserved existing field precedence (`se1_f_freshness_change_classifies_capability_changes`).
  - `ai/src/profile.rs`: deliberately updated the SE1 test pinning capability-only changes as no difference to expect `CapabilitiesChanged`; added omitted-vs-explicit-default equivalence across NEED, SHELL and both.
  - `cli/src/tests.rs`: embedded pre-dispatch capability refusal with zero requests for NEED disable and SHELL enable; omitted-vs-explicit-default acceptance with a normal dispatch.
  - `cli/src/daemon.rs`: daemon pre-dispatch recheck accepts equivalent defaults and refuses NEED/SHELL/simultaneous changes after resolution with the diagnostic naming capabilities and `nothing was sent`.
  - `tui/src/app/tests/provider_config.rs`: named-profile editor freshness gate refuses capability-only changes (NEED disable and SHELL enable) with zero provider bodies, then the next send dispatches under the freshly adopted capabilities.
  - `ai/tests/se1_shell.rs`: admitted turn keeps its SHELL snapshot through a pending approval after the host adopts a fresh disabled config; the next turn uses the fresh disabled capability without executing.
  - Existing tests still cover unchanged/omitted path, non-capability freshness classes, NEED snapshot stability and retained-session later-turn adoption.
- Verification:
  - Baseline gap reproduced: `cargo test --manifest-path ai/Cargo.toml se1_freshness_change_still_ignores_capabilities_only_differences -- --nocapture` passed at the accepted baseline, pinning `freshness_change(...) == None`.
  - Targeted freshness tests:
    - `cargo test --manifest-path ai/Cargo.toml se1_f -- --nocapture` -> 3 unit + 1 shell test passed.
    - `cargo test --manifest-path cli/Cargo.toml se1_f -- --nocapture` -> 3 unit tests passed.
    - `cargo test --manifest-path tui/Cargo.toml se1_f -- --nocapture` -> 1 editor test passed.
  - Affected regression suites:
    - `cargo test --manifest-path ai/Cargo.toml` -> 365 unit + all integration suites passed (1 ignored release perf probe).
    - `cargo test --manifest-path cli/Cargo.toml --bin gev` -> 166 passed, 2 ignored on rerun. The first run had one transient failure in pre-existing `a8e_model_add_stored_provider_completes_and_answers`; it passed isolated and on the full rerun.
    - `cargo test --manifest-path cli/Cargo.toml --test cli_pipes` -> 46 passed.
    - `cargo test --manifest-path tui/Cargo.toml --lib` -> 743 passed.
  - Standalone package checks (each run individually, all passed):
    - `cargo check --manifest-path Cargo.toml --all-targets`
    - `cargo check --manifest-path ai/Cargo.toml --all-targets`
    - `cargo check --manifest-path cli/Cargo.toml --all-targets`
    - `cargo check --manifest-path tui/Cargo.toml --all-targets`
  - Clippy: no new diagnostics in changed files. `ai` and `tui` exit 0 with inherited warnings only; root exit 0 inherited warnings only; `cli` exits 101 on pre-existing deny `clippy::never_loop` in untouched `cli/src/daemon.rs:2467`, with no diagnostics on changed code.
  - CI reference: run `50072708546` (workflow `test`) at `64d5ddd85a09c210deaf1c73a4e54e9a22357806` — submitted/queued, not polled (https://github.com/black-ether/gev/actions/runs/50072708546).
- Left over: CI final status pending (not polled); awaiting independent evaluation. `docs/ARCHITECTURE.md` and `docs/ENGINEERING.md` still describe the freshness gate as six fields (not edited per AGENTS.md documentation rule). Existing CLI clippy deny and inherited warnings unchanged. SE2 not started; PowerPath remains on hold. No new dependencies, watcher/reload subsystem, lifecycle redesign, collector/redaction/custody changes, production subprocess execution, daemon protocol changes, CLI/editor shell enablement, or unrelated lint cleanup.

## Original prompt

before you start, follow AGENTS.md, create the task record for this session and log the log start time before you do anything else

Accepted SE1 implementation:
417337ad2e0ef5f2d8d20b71d6b0830d10c6e361

Last reported documentation tail:
5c807da

Previous task record:
tasks/archive/fix-se1-c4-1217-2012.md

SE1 has received independent ACCEPT from Ether. CI run 50053584215 passed all 12 jobs at the implementation revision.

Verify the actual branch, revision and working-tree state before editing.
Complete the separately planned SE1-F milestone: include capabilities in the existing configuration freshness comparison.

This is a narrow configuration-consistency change. SE1's accepted execution architecture is not under reconsideration.

The governing SE0 decision is reproduced here:

Adding capabilities to freshness_change is a separately accepted slice, SE1-F. It deliberately changes existing NEED behavior and must complete before production shell enablement in SE3.

No external reference document is required to reconstruct this decision. Do not enumerate historical task archives.
Locate freshness_change in:

ai/src/client/config.rs

Inspect its existing comparisons, return values, callers and regression tests.

Extend the comparison to detect changes in effective Capabilities, including both need and shell.

Use the existing freshness refusal mechanism and diagnostic conventions.

Verify the existing call paths for:
- Embedded CLI pre-dispatch freshness.
- Daemon pre-dispatch freshness recheck.
- Editor freshness checking.
Reuse the shared mechanism. Do not introduce separate capability comparison implementations in each host.

Preserve daemon-side configuration authority and the existing protocol.
1. A capability-only change between preparation and the existing dispatch freshness check must refuse the stale preparation.
2. Both enabling and disabling NEED must be detected.
3. Both enabling and disabling SHELL must be detected.
4. Unchanged effective capabilities must not cause refusal.
5. Equivalent effective configuration, including omitted fields versus their explicit default values, must not cause false freshness failures.
6. Existing provider, model, endpoint and authentication freshness behavior must remain unchanged.
7. Existing intentional exclusions from freshness comparison must remain unchanged.
Preserve the accepted per-turn capability snapshot.

A profile edit after turn admission does not revoke an already admitted turn, pending approval or running execution.

Do not introduce new freshness checks inside NEED or SHELL redispatch loops.

Subsequent turns must use the updated capability settings through the existing configuration-resolution mechanism.

Explicit cancellation remains independent of profile editing.
First reproduce the capability-only freshness gap at the accepted baseline.

Add deterministic regression tests covering:
- NEED true → false.
- NEED false → true.
- SHELL true → false.
- SHELL false → true.
- Simultaneous capability changes.
- Unchanged capabilities.
- Omitted versus explicit default settings.
- Existing non-capability freshness comparisons.
- Existing host freshness gates refuse stale preparation without dispatching a provider request.
- Already admitted turns retain their original capability snapshot.
- Subsequent turns respect freshly resolved capabilities.
Locate and deliberately update the SE1 test that pins capability-only changes as producing no freshness difference. This is the authorized behavior change for SE1-F, not a regression.

Use mock providers and mock executors. No real provider requests are required.
Run targeted freshness tests first, followed by affected regression suites.

Run all four standalone package checks individually:
```
cargo check --manifest-path Cargo.toml --all-targets
cargo check --manifest-path ai/Cargo.toml --all-targets
cargo check --manifest-path cli/Cargo.toml --all-targets
cargo check --manifest-path tui/Cargo.toml --all-targets
```
Verify no new Clippy diagnostics.

Submit CI against the implementation revision. Record the run reference without prolonged polling.
- No new dependencies.
- No configuration watcher or reload subsystem.
- No execution lifecycle redesign.
- No collector, redaction or custody changes.
- No production subprocess execution.
- No daemon protocol changes.
- No CLI/editor shell enablement.
- No unrelated lint cleanup.
- No SE2 implementation.
- PowerPath remains on hold.
Commit the implementation and create the Flowork task record.

Report the exact revision, production diff, changed behavior, regression tests, host freshness coverage, package checks and CI reference.

Mark SE1-F as awaiting independent evaluation.

Do not begin SE2.

## Requirements checklist

- [x] Verify branch, revision and working-tree state before editing.
- [x] Reproduce capability-only freshness gap at accepted baseline.
- [x] Extend shared `freshness_change` comparison to effective Capabilities (need and shell).
- [x] Preserve existing freshness refusal mechanism and diagnostics.
- [x] Cover embedded CLI, daemon pre-dispatch, and editor freshness paths via shared mechanism.
- [x] Preserve daemon configuration authority, existing protocol, per-turn snapshot, redispatch behavior, cancellation independence.
- [x] Update the SE1 test pinning capability-only changes as no freshness difference.
- [x] Add deterministic regression tests for all listed cases.
- [x] Run targeted freshness tests then affected regression suites.
- [x] Run all four standalone package checks individually.
- [x] Verify no new Clippy diagnostics.
- [x] Submit CI against implementation revision and record reference.
- [x] Commit implementation and task record.
- [x] Mark SE1-F as awaiting independent evaluation; do not begin SE2.
