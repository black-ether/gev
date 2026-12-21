# Fix Windows CI Git Bash transport fixture portability

- Agent: Pi
- Started: 2026-12-21T12:51:00+08:00
- Completed: 2026-12-21T13:01:50+08:00

## Report

- Outcome: done. Pushed corrective test-fixture change on `feat/se2b3-windows-executor-integration` (later consolidated into `shell-execution` at `2d9e360`; see Closeout), parent `bbf65c6b26e38349a7e386a016572466b5465047`; implementation content remains `9e7f063dd73dc0076cf068188ae88fed024f7ec6`.
- What changed: `ai/src/exec/windows/tests/transport.rs:834` now supplies explicit `TEMP` and `TMP` values from `std::env::temp_dir()` in `native_git_bash_environment_isolation_credentials_and_private_variable`'s prepared environment. No production code changed; credential exclusion, startup isolation, private-variable removal, environment precedence, PATH ordering, HOME/MSYSTEM/EXEPATH assertions, and the test itself are unchanged.
- How: root cause is a fixture portability defect. Failed CI run `50727495465` (`windows-latest` image `win25-vs2026/20261213.340`, Git for Windows `2.56.1.windows.2`) panicked at the second unwrap, `path.find("/windows/system32").unwrap()`, because Git Bash emitted `/tmp/System32` instead of `/c/Windows/System32` in PATH. The fixture's minimal environment had `SystemRoot`, `PATH=C:\Windows\System32`, and `HOME=/prepared-home` but no temp variables. Git for Windows 2.56's MSYS2/UCRT64 runtime falls back to mounting `C:/WINDOWS` on `/tmp` when `TEMP`/`TMP` are absent, so the explicit System32 entry is converted under the `/tmp` mount. Local Git for Windows `2.39.0.windows.1` did not reproduce that mount alias and passed. Supplying explicit existing temp variables restores normal `C:\Windows\System32` -> `/c/Windows/System32` mapping without weakening any assertion.
- Verification:
  - Checkout verified clean at `bbf65c6b26e38349a7e386a016572466b5465047` on `feat/se2b3-windows-executor-integration`, matching origin; history contains implementation `9e7f063` and transport assertion introduction in `25649ee` (test baseline introduced in `7daa8cc`).
  - Failed logs retrieved with `gh run view 50727495465 --log-failed`; failure was `exec::windows::tests::transport::native_git_bash_environment_isolation_credentials_and_private_variable`, `src\exec\windows\tests\transport.rs:900:77`, Windows AI lib 568 passed / 1 failed. Packaging run `50727500423` was at `bbf65c6` and succeeded.
  - Before-fix local reproduction using Portable Git `2.56.1.2` in temporary storage with `PATH="/tmp/git256/root/bin:$PATH"`: exact failing test panicked at `src\exec\windows\tests\transport.rs:900:77` (`Option::unwrap()` on `None`), 0 passed / 1 failed / 568 filtered. Direct env probe produced `PATH=/ucrt64/bin:/usr/bin:/prepared-home/bin:/tmp/System32` and `/tmp` mounted at `C:/WINDOWS`; default Git `2.39.0` produced `/c/Windows/System32` and passed.
  - After-fix exact test: 1 passed / 0 failed with both default Git `2.39.0` and Portable Git `2.56.1.2`.
  - Focused transport suite `cargo test --manifest-path ai/Cargo.toml --lib transport:: -- --test-threads=1`: 27 passed / 0 failed / 542 filtered with default Git `2.39.0`, and 27 passed / 0 failed / 542 filtered with Git `2.56.1.2`. Covers all transport resolution, environment block, PowerShell transport, native Git Bash isolation/fidelity/runner-equivalence/long-command and supervisor regression tests.
  - `git diff --check` passed.
- Left over at completion: full CI was not dispatched and remote workflows were not polled per instruction, so CI acceptance of the corrective commit remained pending at that time. Temporary reproduction Git installation was removed after verification.

## Closeout

- Full CI: test workflow run `50732629635`, 12/12 jobs passed at `2d9e3606c8ced66a2d82c1dc83d023017401a84c` (corrective commit plus this task record; C1 changed only the test fixture and records).
- Release packaging: run `50727500423` passed at `bbf65c6b26e38349a7e386a016572466b5465047`; retained because C1 changed no production or packaging inputs.
- Independent ACCEPT: Hana SE2B3-E1 for SE2b.3 (production implementation `9e7f063dd73dc0076cf068188ae88fed024f7ec6`, verification archive `bbf65c6b26e38349a7e386a016572466b5465047`).
- Consolidation: consolidated into `shell-execution`; clean baseline `2d9e3606c8ced66a2d82c1dc83d023017401a84c`.

## Original prompt

```text
# SE2B3-C1 — Windows CI Transport Failure

Branch: `feat/se2b3-windows-executor-integration`

Implementation: `9e7f063dd73dc0076cf068188ae88fed024f7ec6`

Current archive: `bbf65c6b26e38349a7e386a016572466b5465047`

SE2b.3 has independent ACCEPT from Hana, but full CI failed.

Failed test run: `50727495465`

Successful packaging run: `50727500423`

Both ran at `bbf65c6`.

## Failure

`exec::windows::tests::transport::native_git_bash_environment_isolation_credentials_and_private_variable`

`ai/src/exec/windows/tests/transport.rs:900:77`

`Option::unwrap()` on `None`.

Windows AI library: 568 passed, 1 failed.

## Assignment

1. Verify the clean checkout and exact revision.
2. Inspect the failing assertion, its introduction history and the relevant Git Bash transport behavior.
3. Retrieve the relevant failed CI logs. Identify the missing value and establish why the runner differs from the local environment.
4. Determine whether this is a fixture portability defect, an implementation defect or an environmental failure.
5. Reproduce the relevant condition locally where practical.
6. Apply the smallest justified correction.

Do not weaken credential exclusion, startup isolation, private-variable removal or environment-precedence assertions merely to make CI pass.

Do not silently skip the failing test or substitute a weaker assertion.

If the root cause cannot be established, stop and report the missing evidence rather than making a speculative correction.

Run the focused transport suite and affected regression tests. Record commands, counts, root cause, before/after evidence and exact revisions.

No decomposition, unrelated refactoring, dependency changes or broad historical stability campaigns.

Archive the corrective task, commit and push unmerged.

Do not dispatch full CI or poll remote workflows.

Stop for review.
```

## Requirements

- [x] Verify clean checkout and exact revision.
- [x] Inspect failing assertion, introduction history and Git Bash transport behavior.
- [x] Retrieve failed CI logs and establish the missing value and runner/local difference.
- [x] Classify root cause as fixture portability defect, implementation defect or environmental failure.
- [x] Reproduce the condition locally.
- [x] Apply smallest justified correction without weakening assertions.
- [x] Run focused transport suite and affected regression tests; record commands, counts, root cause, before/after evidence and revisions.
- [x] Archive task, commit and push unmerged; no full CI dispatch or remote polling.
