# SE3-C2 production embedded CLI

**Outcome** SE3-C2 is complete at production revision `4cd3c114ce2c384a788415f47a767bed36402a47` on `feat/se3-c-embedded-cli`. The branch is ready for consolidated independent C evaluation.

**What changed** Eligible embedded asks with explicit SHELL now execute through EmbeddedOwner, the shared Session driver and B3 finish. The route handles Ctrl+C and retirement, accounts for cumulative non-execution time, delivers committed answers after custody finish, and uses D recording and bounded diagnostics. SHELL defaults off and ineligible asks stay executor-free.

**Verification** Affected tests preceded the full AI, CLI and editor native regressions on Windows and Debian WSL. The normal release binaries passed native execution, provider feedback, piped I/O, terminal-input cancellation, and closed-stream checks. The Linux delegation `ETXTBSY` occurrence, rerun, and exact C1 comparison are recorded below.

**Left over** Consolidated independent C evaluation, manual keyboard coverage and SE3-E's macOS, real-provider, and release acceptance. No outstanding CI was polled. The Flowork entry clock was recorded after the initial branch and procedure read.

- Agent: Codex
- Started: 2026-12-24 20:43:19 +08:00 (first explicit clock read, after initial Flowork discovery)

## Original prompt

Implement SE3-C2. Follow Flowork.

C1 local implementation checkpoint is accepted.

Continue on `feat/se3-c-embedded-cli` from the current C1 closeout. Verify ancestry of production revision `c71390ec96243755cfffffb37c7da06f2728a15c` and fixture correction `26fae67dfdd1c1de8e1c5101f51d8a7664ce6a81`.

Use the amended `docs/SE3-C-IMPLEMENTATION-PLAN.md`, Step 2 and development gates. Consult the accepted A/B/D contracts and C1 launch audit as necessary.

Complete the production embedded CLI attachment:

- Reuse EmbeddedOwner, the existing Session driver and B3 finish.
- Connect the actual production route for explicitly enabled, eligible SHELL invocations.
- Preserve C1 eligibility restrictions and final freshness checks.
- Implement physical Ctrl+C handling, cancellation and retirement.
- Implement cumulative non-execution timeout accounting across same-poll redispatch.
- Preserve authoritative custody, answer delivery and exit-status precedence.
- Integrate existing D recording and bounded diagnostics.
- Preserve live observation boundaries without implementing a renderer.

SHELL remains disabled by default. No approval cards. Enabled-but-ineligible invocations must report a bounded reason and remain executor-free.

Exercise the actual production CLI executable using controlled local provider fixtures and native command execution. Do not defer production attachment to E.

Include exact configuration and invocation instructions for owner manual testing in the closeout.

Run affected tests before required native regressions. Preserve existing acceptance criteria and report exact revisions, failures, reruns and limitations.

Do not wait for outstanding CI, modify gevh, expand credential backend support or begin unrelated refactoring.

Archive, commit and push. Stop at the C2 completion gate for consolidated independent C evaluation.

## Requirements

- [x] Verify C1 ancestry and preserve admission, freshness and executor-free routes.
- [x] Attach eligible production CLI invocations through EmbeddedOwner, Session and B3 finish.
- [x] Verify native terminal interrupt input, retirement, cumulative timeout, delivery, status and D recording.
- [x] Exercise the production executable and run affected tests followed by native regressions.
- [x] Record owner reproduction, revisions and limitations. Archive, commit and push to the C2 gate.

## Baseline and composition checkpoint

`a89909004a54359f537ed093559cdcf3b0ee87b2` was checked out on `feat/se3-c-embedded-cli` with a clean tree. Both requested full C1 SHAs passed `git merge-base --is-ancestor`. Normal locked release CLI builds at this baseline measured 9,920,512 bytes on Windows and 13,850,224 bytes on Debian WSL. The existing modified WSL checkout was preserved. Native C2 builds use a detached ext4 worktree.

Before production routing, Windows `cargo test --locked --manifest-path cli/Cargo.toml --bin gev --test se3_embedded --no-fail-fast` passed 190 CLI unit tests and 22 owner tests. The first focused composition run executed both native command and redispatch, then failed because the new fixture expected a D shutdown warning row from a clean run. The corrected fixture checks the accepted clean-close behavior and the focused rerun passed.

The first Windows production `cli_ask production_` run sent malformed SSE because the previous one-line stub escaped quotes and backslashes only. The fixture now serializes SSE data as JSON. Both focused production tests passed on rerun. The subsequent affected Windows run included the `gev` unit target, `se3_embedded`, `cli_ask` and `cli_delegate`. Focused reruns passed handler restoration, both capability edit directions and credential-exclusion edits at the final gate.

## Implementation

- Composition checkpoint `cb869c48db9020e138ea8b72efaae5161304586b` introduced the shell-aware driver, interrupt bridge, and shared delivery path. Production candidate `4cd3c114ce2c384a788415f47a767bed36402a47` connects the route at `dispatch_after_prepare` and is the revision used for native release and regression verification. The two C1 ancestors are `c71390ec96243755cfffffb37c7da06f2728a15c` and `26fae67dfdd1c1de8e1c5101f51d8a7664ce6a81`.
- The shell-aware route retains explicit effective SHELL, the C1 launch exclusions, and the final selected-configuration and exclusion checks. The final checks run after recording bootstrap and again before a soft-cap retry. They acquire no configuration lock. An initially ineligible scope continues through the same driver with no executor and a bounded diagnostic.
- The Session poll exposes only execution installation and consumption time boundaries. The driver's 300 s cumulative budget charges bootstrap, provider, redispatch, and other host work. It pauses only for the installed worker. The native 120 s default, 600 s clamp, and cleanup budgets remain authoritative. A stop preserves the poll batch and request snapshots, retires the host generation, and cancels the open turn and any same-poll redispatch.
- Clean completion requires B3's affirmative custody evidence. Status 3 precedes a clean interrupt at 130, followed by turn or delivery failure at 1, then success at 0. The committed answer is delivered after custody finish even on status 3 or a late interrupt. B3's three-second custody window, D's structured health projection, and the shared 100 ms final recording and diagnostic window remain separate from stdout and process exit latency.

## Native verification

Hosts were Windows x64 MSVC, Rust 1.100.0, and Debian 13 WSL x64, Rust 1.98.1, on ext4. Tests used the default parallel harness. Windows used an isolated test target and an ordinary environment block. WSL used a detached worktree and a task-local wrapper for the installed Git 2.47.3 binary, exec path and templates so editor fixtures that replace HOME still find Git. The WSL broad runs used `CARGO_PROFILE_TEST_DEBUG=0` to avoid repeatedly compressing the 176 MiB debug test image in the unchanged update fixture. The affected WSL runs used the default test profile. Assertions and test selection stayed enabled.

```text
cargo test --locked --manifest-path ai/Cargo.toml --lib session::
cargo test --locked --manifest-path cli/Cargo.toml --bin gev --test cli_ask --test se3_embedded --test cli_delegate --no-fail-fast
cargo test --locked --manifest-path ai/Cargo.toml --all-targets --no-fail-fast
cargo test --locked --manifest-path ai/Cargo.toml --features test-support --test se3_a_admission
cargo test --locked --manifest-path cli/Cargo.toml --all-targets --no-fail-fast
cargo test --locked --manifest-path tui/Cargo.toml --all-targets --no-fail-fast
cargo build --locked --manifest-path tui/Cargo.toml
cargo build --locked --release --manifest-path cli/Cargo.toml
python scripts/check-windows-launchers.py
```

Affected AI Session targets passed 11 tests on Windows and 10 on WSL. Affected CLI targets passed the 192 Windows or 193 WSL unit tests, 19 binary asks and 24 embedded-owner tests each. Windows delegation passed 26 tests. WSL delegation initially passed 26 with one failure, and all 27 passed on the full-target rerun. The native ignored prompt-restoration fixture was run separately on both hosts under a terminal harness. Accepted text and Escape both restored the original input mode and refused scope after masked setup. Windows also passed the prior-handler restoration subprocess using an isolated console. The launcher detector found 25 reviewed forms and 64 findings including 39 path-based test findings. A copied source tree with one deliberately unreviewed site produced exit 1 and named that site. The release builds used the normal feature set. No manifests or lockfiles changed.

| Normal release binary | C1 closeout baseline `a899090` | C2 candidate `4cd3c11` | Increase |
| --- | ---: | ---: | ---: |
| Windows x64 | 9,920,512 B | 10,413,056 B | 492,544 B |
| WSL x64 | 13,850,224 B | 14,279,696 B | 429,472 B |

The broad suites passed on both hosts. Counts are passing tests per target and exclude nested subprocess summaries. A zero under a platform-specific suite means its target compiled and the tests were gated out. The collector performance probe and two CLI release-bundle fixtures remained at their repository-ignored settings. The third CLI ignore was the terminal fixture exercised separately. The real-provider tests stayed at their default opt-out settings.

| Package / target | Windows | WSL |
| --- | ---: | ---: |
| gev-ai library | 684 | 501 |
| ai_client | 11 | 12 |
| ai_host_proof | 5 | 5 |
| ai_real_provider | 2 | 2 |
| ai_session | 16 | 16 |
| ai_stored | 3 | 3 |
| c1_downgrade_gate | 1 | 1 |
| se1_collector_memory | 1 | 1 |
| se1_collector_perf | 0, 1 ignored | 0, 1 ignored |
| se1_shell | 54 | 52 |
| se2a1_unix | 0 | 17 |
| se2a1_unix_probes | 0 | 5 |
| se2a1_unix_reclamation | 0 | 5 |
| se2a2_unix | 0 | 18 |
| se2a3_unix | 0 | 51 |
| se2b3_windows | 4 | 0 |
| se2h2_unix | 0 | 7 |
| se2h3a_macos_probes | 0 | 0 |
| se2h3b_linux | 0 | 11 |
| se2h3b_macos | 0 | 0 |
| se3_a_admission, also rerun with test-support | 4 | 3 |
| **gev-ai total** | **785** | **710** |
| gev CLI unit tests | 192 | 193 |
| cli_ask | 19 | 19 |
| cli_command | 11 | 13 |
| cli_delegate | 26 | 27 |
| cli_model | 4 | 4 |
| cli_pipes | 50 | 69 |
| cli_recovery | 1 | 1 |
| cli_setup | 3 | 3 |
| se3_embedded | 24 | 24 |
| **gev-cli total** | **330** | **353** |
| gev-editor library | 744 | 744 |
| gev-editor binary | 7 | 7 |
| ai_a7a | 5 | 5 |
| golden | 2 | 2 |
| highlight | 9 | 9 |
| state_cli | 2 | 2 |
| **gev-editor total** | **769** | **769** |

The production release binaries both ran against the blocking loopback fixture in this record. A terminal ask and a redirected ask created the marker in the invocation directory, reported the harmless command's exit 7 and output in the provider follow-up, wrote D start/end evidence, and printed only the final answer. Default-off tests ran no command and emitted no unavailability note. Enabled-but-ineligible runs emitted the note with a plain answer, and a proposal on the same route received a typed no-executor refusal before the final answer. Closing stdout produced status 1 after a clean turn, with a recording footer. Closing stderr preserved the answer and status 0. Automated tests also exercised repeated text, distinct dispatch identities, malformed mixed NEED/SHELL replies, generation-only behavior, same-poll request retirement, a fake-clock worker pause longer than 300 seconds, interrupt-versus-expiry precedence, late custody deposits and unsettled health.

Repeated SIGINT on WSL and repeated `CTRL_C_EVENT` in an isolated Windows console each returned 130 during a silent provider request, a running native command, and a silent follow-up after a completed command. The native command fixture reached its acquisition marker, contained only `started` at CLI exit, and recorded cancellation. The PTY VINTR and ConPTY terminal-input tests each returned 130 before acquisition and during native execution. Signal-to-process-exit times were under 0.12 s in these fixtures. They are kept separate from the registry, retirement and flush assertions in `se3_embedded`. The tests injected Ctrl+C through the actual terminal input path. A physical keyboard and separate Windows desktop terminal applications still need manual coverage. Windows keeps the prior console handling model, including a launcher's inherited Ctrl+C-ignore setting. [Console control handler](https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler) · [Console input modes](https://learn.microsoft.com/en-us/windows/console/high-level-console-modes) · [ConPTY session setup](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)

### Failures and reruns

- On `4cd3c11`, the first WSL affected `cli_delegate` run failed `editor_bindings_keep_a_restricted_installation_restricted` with exit 1 and `Text file busy (os error 26)` while launching the registered fixture. The exact candidate's default-parallel `cargo test --locked --manifest-path cli/Cargo.toml --test cli_delegate --no-fail-fast` rerun passed 27/27. The byte-identical delegation code exits ahead of ask preparation. A controlled held-writer probe reproduced the same error and exit on the exact `a899090` and `4cd3c11` release images, and both exited 0 after the fixture's writer was closed. The first probe used a script and correctly hit the native executable gate, so the controlled rerun used a harmless native ELF fixture. The spontaneous occurrence's writer remains unidentified. D's separately documented registry-lock observation remains open. [D delegation evidence](evl-se3-d-e1-1224-1632.md#10-the-two-unexplained-linux-delegation-failures)
- Windows release execution succeeded on the first two smoke attempts, while D refused the Python-created destination. The Windows temp and workspace directories had extra write ACL entries, and Python 3.14's private-directory creation granted the `OWNER RIGHTS` principal even under the user-owned test root. The unchanged release binary passed D recording after the fixture created an ordinary child under the existing user-owned test root. No production privacy rule was changed.
- The first Windows opt-in C1 prompt rerun lacked valid console standard handles. Reopening `CONIN$` and `CONOUT$` in the test launcher made both restoration cases pass. The same launcher made the ConPTY screen capture deterministic for the normal release answer. Its first interrupt rerun delivered Ctrl+C to the Python launcher too. The launcher kept a no-op Python SIGINT handler on the next run while the CLI handled the console event. Both terminal interrupt cases then passed on the same release binary.

## Owner manual test

Use two terminals and the normal release executable. From the repository root, update the feature branch and rebuild before the test.

```text
git switch feat/se3-c-embedded-cli
git pull --ff-only
cargo build --locked --release --manifest-path cli/Cargo.toml
```

In the first terminal, from the repository root, start the loopback test provider. Use `python3` on Unix or `python` on Windows. Restart the provider before each independent test because its scripted replies advance with the request number.

```text
python cli/tests/support/se3_c2_provider.py --mode run --port 8765
```

In the second terminal, begin in the repository root. On Unix, set up a disposable config and work directory as follows.

```sh
repo=$PWD
mkdir -p "$HOME/.gev/tmp/gev/tests"
fixture=$(mktemp -d "$HOME/.gev/tmp/gev/tests/se3-c2-manual.XXXXXX")
mkdir -p "$fixture/config/profiles"
cat > "$fixture/config/ai.toml" <<'EOF'
log_dir = ""
[[providers]]
name = "C2 Fixture"
base_url = "http://127.0.0.1:8765/v1"
model = "fixture-model"
auth = "none"
EOF
cat > "$fixture/config/profiles/c2.toml" <<'EOF'
provider = "C2 Fixture"
[capabilities]
need = true
shell = true
EOF
export GEV_CONFIG_DIR="$fixture/config"
export GEV_AI_LOG_DIR="$fixture/logs"
export NO_PROXY=127.0.0.1
cd "$fixture"
"$repo/target/release/gev" --profile c2 "C2 local fixture"
printf 'status=%s\n' "$?"
```

On Windows, use the equivalent setup in PowerShell 7. The directory created here inherits the user's test directory ACL. The recording backend can refuse other destinations if their ACLs do not pass its privacy checks.

```powershell
$repo = (Get-Location).Path
$fixture = Join-Path $env:USERPROFILE ('.gev\tmp\gev\tests\se3-c2-manual-' + [guid]::NewGuid().ToString('N'))
$profiles = Join-Path $fixture 'config\profiles'
New-Item -ItemType Directory -Force -Path $profiles | Out-Null
@'
log_dir = ""
[[providers]]
name = "C2 Fixture"
base_url = "http://127.0.0.1:8765/v1"
model = "fixture-model"
auth = "none"
'@ | Set-Content -Encoding utf8NoBOM (Join-Path $fixture 'config\ai.toml')
@'
provider = "C2 Fixture"
[capabilities]
need = true
shell = true
'@ | Set-Content -Encoding utf8NoBOM (Join-Path $profiles 'c2.toml')
$env:GEV_CONFIG_DIR = Join-Path $fixture 'config'
$env:GEV_AI_LOG_DIR = Join-Path $fixture 'logs'
$env:NO_PROXY = '127.0.0.1'
Set-Location $fixture
$gev = Join-Path $repo 'target\release\gev.exe'
& $gev --profile c2 'C2 local fixture'
$LASTEXITCODE
```

- **Normal execution.** Expect status 0 and exactly `C2 fixture final answer.` on stdout. The shell writes `ran` to `execution-marker` in the invocation directory and exits 7. The fixture prints the follow-up request's execution observation, including exit 7 and `c2-native-output`. Look for matching `execution_start` and `execution_end` dispatch IDs in `logs/*/events.jsonl`.
- **Redirected streams.** Restart the provider in `run` mode. On Unix run `printf 'document\n' | "$repo/target/release/gev" --profile c2 'C2 local fixture' > answer.txt 2> notes.txt`. On Windows run `'document' | & $gev --profile c2 'C2 local fixture' > answer.txt 2> notes.txt`. Check the same status, answer, and execution evidence.
- **Default-off control.** Restart the provider in `run` mode and use `--provider 'C2 Fixture'` in place of `--profile c2`. The one provider reply is returned as ordinary answer text. Expect no change to the marker, no follow-up request, no new recording, and no execution-unavailable diagnostic.
- **Ineligible control.** Create `config/state.toml` with the three lines below and restart the provider in `plain` mode. Run the enabled profile and expect status 0, one plain answer, and the bounded unavailability diagnostic. Restart in `run` mode for a second enabled test. Expect a follow-up containing `no shell executor attached`, the final answer, and no change to the marker. Remove this test-only state file before testing interrupts.

```toml
[[ai_providers]]
name = "skipped"
api_key_env = 42
```

- **Ctrl+C before execution.** Restart the provider with `--mode hold`. Invoke the enabled profile in the foreground. After the provider prints `request 1`, press Ctrl+C at the CLI terminal. Expect status 130, empty answer stdout, and no new marker line.
- **Ctrl+C during execution.** Restart the provider with `--mode retire` and invoke the enabled profile again. Press Ctrl+C after `started` appears in `execution-marker`, before the 30-second sleep completes. Expect status 130, no `escaped` line, and a cancelled terminal result. `--mode follow-up` holds request 2 after a clean command exit. Ctrl+C there should return 130 with no final answer.
- Stop the local provider and remove the disposable fixture directory when finished.

## Resources

Removed the task-owned Windows test target and scratch files, WSL detached worktree and native target, and disposable probe directories. The two pre-existing changes in the persistent WSL checkout remain in that checkout. The Windows repository's normal release binary is built at the production revision. The delivery worktree is clean after the closeout commit.

Completed: 2026-12-24T21:41:33.6101213+08:00
