# fix — SE2-H-C1 Windows compatibility and verification corrections

## Report

- **Outcome:** Done for the requested C1 corrections; awaiting review. Branch `fix/se2-h-c1-windows-compat` created from evaluated revision `26089ccb3db14163f8f28b48e19b93de55514800`; not merged. No active-process policy change, custom monitoring, Unix production change, host enablement, SE3 work or CI dispatch. The total-membership specification decision remains with the owner.
- **What changed:**
  - `ai/src/launch/windows.rs`: restricted-launcher environment validation now preserves legitimate Windows hidden special entries beginning with `=` and containing no further `=` (including inherited drive-current-directory entries such as `=C:`), while retaining empty/NUL/ordinary-`=` rejection and case-insensitive duplicate checks. The separate prepared shell-environment contract in `ai/src/exec/windows/transport/encoding.rs` is untouched. Added launcher tests plus `ai/src/launch/windows/native_tests.rs` native child-preservation coverage; the integration test pins that prepared-shell validation still rejects special names.
  - `scripts/check-windows-launchers.py`: refreshed the reviewed `cli/src/document.rs` non-Windows rrg entry to the exact current line `let mut command = Command::new(rrg);`.
  - `MAP.md`, `ai/src/exec/windows/resources.rs`, `ai/src/exec/windows/lease.rs`: qualified that exact sized bytes are computed/submitted, while Windows `JobMemoryLimit` readback/enforcement is page-granular and can round an odd-page submission down. Tests: `ai/src/exec/windows/tests/resources.rs` pins exact odd-page sizing; `ai/src/exec/windows/tests/job_limits.rs` reproduces Codex's 262,145-page case (available 1,073,745,920; submitted 536,872,960; readback 536,870,912; active 256; exit 0; reclaimed).
  - `ai/src/exec/windows/tests/resource_verification.rs` and `tests/support.rs`: added Codex's genuine nested-job topology (outer leader -> child joins inner job -> three grandchildren under ancestor limit 4: spawned 2, refused 1, peak active 5 including conhost, Exited(0)/Complete/Reclaimed) and the flag-off control (flags `0x2200`, ActiveProcessLimit field 3 ignored without its flag: 3/3 children spawned, readback active field 0).
- **How:** Reproduced the environment failure before correction under `cmd.exe` (which carries `=C:`), fixed launcher name validation without widening ordinary validation or the prepared shell contract, refreshed the detector entry, added native readback and control tests, and ran the affected Windows suites.
- **Verification (native Windows x86_64 MSVC):**
  - **Before correction:** via `cmd.exe /d /c` from drive C: `extension_install_copies_declared_files_and_requires_an_explicit_grant` failed at `cli/tests/cli_delegate.rs:565` (status 1 instead of 513, `launch environment entry 0 has an invalid name`); `extension_dispatch_ignores_decoys_preserves_managed_env_and_does_not_inherit_handles` failed at line 1185 with the same reason. Direct PowerShell `extension_dispatch...` passed at baseline.
  - **After correction:** whole `cli_delegate` suite via `cmd.exe`: **26 passed, 0 failed**; via PowerShell: **26 passed, 0 failed**. Together these cover cleared and inherited extension environments, case-insensitive managed `GEV_EXTENSION_DATA_DIR` override, exit propagation (513 and child exit 42), and restricted handle inheritance.
  - `ai/Cargo.toml --lib launch::windows`: **26 passed, 0 failed** (includes native special `=C:` child entry and separate prepared-shell rejection).
  - `ai/Cargo.toml --lib exec::windows::tests::job_limits`: **6 passed, 0 failed** (includes odd-page readback case).
  - `ai/Cargo.toml --lib exec::windows::tests::resources`: **11 passed, 0 failed** (includes odd-page exact sizing).
  - `genuine_nested_job_grandchildren_and_flag_off_controls`: **1 passed, 0 failed**.
  - `ai/Cargo.toml --lib exec::windows`: **188 passed, 0 failed** (full affected Windows executor suite).
  - Detector: `python scripts/check-windows-launchers.py` -> `reviewed=25 findings=55 path-test-only=30`, exit 0. Positive control appending unreviewed `std::process::Command::new("unreviewed-tool")` to `cli/src/extensions.rs`: exit 1, reported `cli/src/extensions.rs:783`; restored and clean rerun exit 0 (`cli/src/extensions.rs` unchanged).
  - `cargo check --locked --offline --manifest-path ai/Cargo.toml --all-targets` and same for `cli/Cargo.toml`: passed (pre-existing warnings only). `git diff --check`: clean. `rustfmt --check` still reports pre-existing formatting differences in touched legacy files; no mass reformat.
  - **Not run / accounted:** full cross-platform CI (prohibited), Unix/macOS targets (not modified, not executable here), `gev-editor`/`rrg` suites (untouched), interactive H2 manual evidence and H3 findings (outside C1), and owner total-membership policy decision.
- **Left over:** E1 H2 manual evidence and H3 findings remain open outside this C1 scope; owner decision on total-membership interpretation (no active-process policy changed here).


Agent: pi (DeepSeek-V4.1-Flash-1214)
Started: 2026-12-22 16:10:38 +0800
Completed: 2026-12-22 16:19:10 +0800
Branch: `fix/se2-h-c1-windows-compat`
Base: `26089ccb3db14163f8f28b48e19b93de55514800`

## Requirements checklist

- [x] Reproduce the environment regression before correction and verify afterward through both `cmd.exe` and PowerShell.
- [x] Resolve E1 finding 1: preserve legitimate Windows special environment entries (including inherited drive-current-directory entries such as `=C:`) in the restricted launcher, retaining ordinary environment validation and the separate prepared shell-environment contract.
- [x] Resolve E1 finding 4: refresh the precise reviewed rrg launcher detector entry; run the detector and its positive control.
- [x] Qualify `JobMemoryLimit` readback documentation and tests to distinguish exact submitted bytes from page-granular effective limits, including the odd-page measurement case.
- [x] Preserve the genuine nested-job and flag-off controls established by Codex where practical.
- [x] Cover cleared and inherited extension environments, managed overrides, exit propagation and restricted handle inheritance through both `cmd.exe` and PowerShell.
- [x] Run affected native Windows regression suites.
- [x] Record verification evidence, archive the task record, commit, push the corrective branch and stop for review.

## Boundaries

Do not change the active-process policy or implement custom process monitoring. The total-membership specification decision belongs to the owner. Do not modify Unix production code, enable hosts, begin SE3, dispatch full CI or merge.

## Original prompt (verbatim)

```text
# SE2-H-C1 — Windows compatibility and verification corrections

Follow Flowork.

Base: `26089ccb3db14163f8f28b48e19b93de55514800`

Read the SE2-H-E1 independent evaluation and the authoritative references:

- `C:/Users/ncode/scripts/gev-docs/context/SE2-H-IMPLEMENTATION-PLAN-PI.md`
- `C:/Users/ncode/scripts/gev-docs/SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md`
- `C:/Users/ncode/scripts/gev-docs/SE0-FINAL-AMENDED-SPECIFICATION.md`

Create a corrective branch from the evaluated revision.

## Required corrections

1. Resolve E1 finding 1: preserve legitimate Windows special environment entries in the restricted launcher, including inherited drive-current-directory entries such as `=C:`. Preserve ordinary environment validation and the separate prepared shell-environment contract.

2. Resolve finding 4: refresh the precise reviewed rrg launcher detector entry. Run the detector and its positive control.

3. Qualify JobMemoryLimit readback documentation and tests to distinguish exact submitted bytes from page-granular effective limits. Include Codex's odd-page measurement case.

4. Preserve the genuine nested-job and flag-off controls established by Codex where practical.

## Verification

Reproduce the environment regression before correction and verify afterward through both cmd.exe and PowerShell.

Cover cleared and inherited extension environments, managed overrides, exit propagation and restricted handle inheritance.

Run affected native Windows regression suites.

## Boundaries

Do not change the active-process policy or implement custom process monitoring. The total-membership specification decision belongs to the owner.

Do not modify Unix production code, enable hosts, begin SE3, dispatch full CI or merge.

Target active time: 10–15 minutes.

Commit, push the corrective branch and report exact revisions and evidence. Stop for review.
```
