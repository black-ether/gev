# SE3-C implementation plan — embedded CLI attachment

Use the consolidated `shell-execution` revision `3d3e55704b60a299f8f07dfd166e680b9583cc31` on
`feat/se3-c-embedded-cli`. SE3-A, B and D supply the accepted ownership, dispatch, retirement,
finish and recording interfaces. The owner accepts D locally and architecturally. Runner
cancellations and queue delays move the outstanding macOS verification to SE3-E. Proceed with C
without waiting for or rerunning D CI.

This plan implements [Section C of the master
plan](SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md#c--embedded-ask-only) against the current sources.
The sequence has two steps. Prove launch eligibility and prepare the scope, then exercise the
complete owned ask with the existing driver and finish path. Exercise the exact composition through
a test-only entry first. Once the launch eligibility, ownership and safety proofs pass, connect the
production call and verify a normal CLI build locally in C using the existing explicit SHELL
configuration. Proceed directly between the two exercises. SHELL remains disabled by default.
Final cross-platform verification and release acceptance remain in E.

## 1. Establish eligibility and prepare one scope

**Use the real routing boundary.** `main.rs::main` performs update recovery before `run_invocation`
and ends in `process::exit`. In `ai_route`, command generation is selected before the ordinary ask.
In `ask.rs::ask_with_prompt`, document construction precedes provider setup, daemon asks branch out
ahead of `prepare_for_backend`, and the prepared embedded ask enters
`prepare.rs::dispatch_after_prepare`. Put the sole owned route at that last boundary, only for an
embedded ordinary ask with effective `cfg.capabilities.shell`. Keep the existing shell-off branch
and the shared driver constructor executor-free. `Capabilities::default` is NEED on and SHELL off.
Effective configuration comes from the existing profile and invocation selection resolution. No new
flag, shell selector, terminal requirement or per-command decision. Piped stdin remains question or
document input and redirected streams remain eligible. [Routing](../cli/src/main.rs) ·
[Ask](../cli/src/ask.rs) · [Preparation](../cli/src/prepare.rs) ·
[Capabilities](../ai/src/client/config.rs)

**Close the reachable launch audit before attachment.** Recheck the locked normal dependency trees
and candidate call graph, including native helpers, macros and worker threads. Inspect all four
target trees locally, with runtime coverage on the available native development hosts and the
remaining native matrix in E. Run `python scripts/check-windows-launchers.py` and its
unreviewed-launch positive control in a disposable copy. The detector covers first-party sites and
supplements the reachability proof. Trace each relevant inheritance window through parent closure or
the last retained inheritable resource.

| Reachable path | Required proof |
| --- | --- |
| Startup, extension dispatch, document setup | Recovery, management and successful delegation occur outside the owner. The `--file` rrg subprocess finishes before scope preparation. Preserve absolute restricted Windows Hidden launch, Unix null stdin and concurrent captured-pipe drain, macOS spawn-gate coverage through spawn, hash and line-count checks, and plain-text degradation. NEED reads the completed in-memory snapshot. |
| Provider setup and terminal | `TerminalPrompt::secret` currently discards the result of `disable_raw_mode`. Carry reliable setup/restoration state into eligibility and show the scoped setup reader is gone on every return, including a read or resize failure. Audit crossterm 0.29's Unix SIGWINCH size fallback to ungated `tput`. Keep event and terminal-size calls out of the owned drive. An uncertain restoration or possible surviving reader makes the scope ineligible. |
| Credential refresh and recording bootstrap | Check each selected store/policy through setup, the recording key lookup and every provider dispatch. Linux keyring → Secret Service → zbus can select the `unixexec` transport from the session bus address. Establish atomic CLOEXEC creation/lifting, handshake exclusion and targeted waits with this path, including after execution with retained custody. Check the native macOS and Windows keyring paths. If protection or non-overlap cannot be established, leave the affected configuration unattached and report the reason. Keep its selected credentials and normal provider path. |
| Owned drive and native executor | Keep existing restricted Windows handles, suspended job assignment, hidden console and reader. Keep Unix registered fork, `setsid`, stdin EOF, signal reset, merged capture, supported SIGCHLD disposition, Linux close-range protection and Darwin spawn gate and child-table bound. Any added handle or descriptor must be private at creation or covered by the applicable gate during creation. Keep interruption, diagnostics and recording in-process. Daemon launch/restart, macOS `ps` and editor Git stay outside this call graph. |

[SE2-H reachability
findings](../tasks/archive/eval-se2-h-e2-host-safety-1222-2123.md#7--reachability-and-deferred-launch-work)
· [Setup prompt](../cli/src/prompt.rs) · [rrg launch](../cli/src/document.rs) · [Credential
backends](../ai/src/gevcard/keyring.rs)

**Use checked configuration inputs for freshness and exclusions.** Keep
`verify_fresh_before_dispatch` and `client::freshness_change` as the authority for the installed
configuration versus freshly resolved profile, provider block/name, endpoint, auth/credential
reference, model and effective NEED/SHELL. The invocation's selection overrides apply to both. For
the shell path, use the same checked provider text and AI slice for the comparison and for
enumerating names in gev-ai. `AiProviders::load_from` can silently supply defaults and
`all_definitions_from_toml_str` returns only usable named definitions. A tolerant fallback or empty
list alone cannot prove the exclusion set. Cover the selected and built-in key names, flat and named
definitions (including shadowed definitions), and `AiSlice.providers` fallbacks. Account for
explicitly named keys in skipped entries or refuse scope preparation if those entries make coverage
ambiguous. Trim names, drop empty references and deduplicate using the existing platform comparison.
Read names only for this purpose. Use bounded safe diagnostic labels for excluded-source errors,
with no names or values in stderr.

Take the scope from a checked snapshot before binding. After slow setup, scope discovery, handler
installation, attachment and D's recording bootstrap, recheck immediately before the first `send`
and again before a soft-cap retry. Revalidate the exclusion set for an already prepared scope
against that final checked snapshot. A changed or unverifiable set after preparation refuses the
send with a rerun diagnostic, even if the selected configuration still compares equal. An initially
ineligible scope can continue as an executor-free ask if the ordinary freshness gate passes. Keep
the existing checked-state read and selection error semantics. This is a point-in-time check across
separate configuration reads. Use existing read/lock behavior, never hold a configuration lock
across launch, provider access or shutdown, and measure any synchronous lock wait separately. After
commit, Session's `turn_capabilities` and pinned scope govern all redispatches. A later profile edit
does not revoke the committed turn. [Freshness gate](../cli/src/prepare.rs) · [Provider
parser](../ai/src/client/config.rs) · [Checked state](../ai/src/aistate.rs)

**Pin cwd, environment and shell together.** Capture an absolute invocation cwd and one `vars_os`
snapshot for shell preparation. The document parent has no role. On Windows remove only inherited
drive-current-directory pseudo-names of the form `=[A-Za-z]:` from this shell source, matching the
native `OsStr` units. Keep the existing prepared-environment validation for ordinary invalid names,
NUL, invalid UTF-16 and duplicates. Keep the shell builder's existing normalization and encoder
checks. Extension delegation continues to use its own inherit-env grant and managed
`GEV_EXTENSION_DATA_DIR` handling through `extensions.rs::spawn`.

Use the platform `prepare_shell_and_env(ShellSelection::Auto, source, exclusions,
DETERMINISTIC_ENV_ADDITIONS)`. Pass the resolved shell, same filtered source and complete exclusions
to `ExecScope`. Check that Session's `build_child_environment`, including its selected-name
safeguard, produces the same map that discovery used. Preserve PATH and activated
venv/Conda/PYTHONHOME and intentional tool variables unless specifically excluded. Existing
shell-init/behavior, exported-function and supervisor-internal filtering applies, followed by
deterministic additions and credential exclusions last. No implicit merge with the launcher's
ambient environment. Verify that an excluded PATH is unavailable to discovery and child execution
and an excluded GIT_PAGER stays excluded after additions. Keep the resolver's allowed search
locations, Bash then sh on Unix, verified native Git Bash then PowerShell 7 on Windows. Keep the
existing worker's cancel, cwd, pinned executable and transport checks. An explicit selection, where
used by the existing resolver, never falls back after failure. Ordinary asks use Auto only. Keep
generation-only Windows PowerShell 5.1 and parent/env dialect guesses out of scope selection.
Transport size checks still apply to the exact private Git Bash or encoded pwsh representation and
Unix argv/env. Same-path executable replacement remains an accepted limitation. [Execution scope and
policy](../ai/src/exec/mod.rs) · [Unix preparation](../ai/src/exec/unix_shell.rs) · [Windows
preparation](../ai/src/exec/windows/transport/encoding.rs) · [Extensions](../cli/src/extensions.rs)

## 2. Compose, drive and finish the embedded ask

**Own one bind and one finish.** Reuse `embedded.rs::EmbeddedOwner::{bind,run_bound,drive}`. The
test convenience `run` fixes recording to Off and `drive` currently supplies an unconditional
freshness callback. Pass the real D setting and the final freshness callback through the same
private composition. Prepare slow fallible prerequisites before binding. Bind at most once using
`PlatformExecutor::for_embedded_host`, keep Unix's sticky process claim (including after a failed
bind) and Windows' anchored registry, and attach the scope and a trait clone of the owner's concrete
Arc to its fresh Driver. Keep the owner outside the fallible/unwind-catching operation. All returns
after bind, including partial attachment, stale configuration, pre-send interrupt and provider
errors, consume it through B3. The owned path sends only with a fully attached scope. Pre-bind
ineligibility (including unsupported target, unresolved shell or unmet launch prerequisite) leaves
both scope and executor absent and keeps effective SHELL and D recording. Emit a bounded stderr
diagnostic at the fallback decision that states SHELL is enabled but execution is unavailable and
gives a safe reason, even if the model proposes no command. The default-off route has no
unavailability diagnostic. A proposal on the fallback path gets Session's typed
`ExecutionRefused` and can still yield a final answer. A bind error ends the owned attempt
with a named failure. Keep A's reserve-time admission, charged-row and outstanding-deposit fences,
and B2's generation/retirement fencing. The one-shot route adds no public Session replacement.
[Private owner](../cli/src/embedded.rs) · [A
evaluation](../tasks/archive/evl-se3-a-embedded-1223-1528.md) · [B
evaluations](../tasks/archive/evl-se3-b-e1-1223-2310.md), [retirement and Windows environment
findings](../tasks/archive/eval-se3-b-e1-lifecycle-1223-2320.md#windows-inherited-environment-rejection)

**Drive Session once and keep its ordered effects.** `session_driver.rs::drive_inner` already serves
embedded and daemon wrappers and has a pre-emission `capture` and a request `Boundary`. Extend that
loop only at the shell-aware embedded boundary. After each poll, capture the complete batch and safe
metadata before fallible emission or cancellation can discard them. Keep `AnswerSink` disposition
handling and continue polling after `ExecutionRefused` unless retiring. Session remains responsible
for strict SHELL/NEED arbitration, four NEED fetches, sixteen SHELL attempts, observation limits and
must-answer behavior. Preserve the identity-before-take rule and one dispatch per committed reply. A
later completed reply with identical command text is a different execution. The CLI consumes typed
outcomes and has no command parser, input adapter, approval card or retry loop. Default-off Q&A and
NEED retain their current prompt and output. `command.rs` keeps `HostPromptKind::CliCommand`,
Session's SHELL veto, generation dialect precedence, cleaner and clipboard. Daemon v8 keeps its
unattached state and no-executor refusal, retained and detached turns, and `Finished` → `Released` →
EOF. The editor stays unattached. [Driver](../cli/src/session_driver.rs) ·
[Session](../ai/src/session.rs) · [Generation](../cli/src/command.rs) ·
[Daemon](../cli/src/daemon.rs)

**Bridge physical Ctrl+C and account for time in the shared loop.** Scope a process interrupt guard
to the shell-aware ask, before the eligible drive and through custody finish and bounded final I/O.
Use the existing `libc`/`windows-sys` surfaces. On Unix, install and restore the SIGINT disposition
and keep terminal ISIG where applicable. On Windows, register/remove a `SetConsoleCtrlHandler`
handler for `CTRL_C_EVENT`, verify processed console input where applicable and preserve/restore any
mode changed. Preserve other events and prior handling. The callbacks only latch an atomic flag. A
redirected stream alone does not prevent signal/control-event handling. A failed required setup
leaves the scope ineligible. Keep the latch alive through answer delivery/status selection so an
interrupt during cleanup or after answer commit preserves the answer and can still select 130.
Include the final latch sample in B3's existing status selection after fallible delivery. Restore
the handler and any terminal state before returning to `main`.

Sample the latch before and after slow send/retry gates, around each poll batch and before any
further wait or delivery. On interrupt, invalidate the host generation and cancel the whole active
turn. This signals `ExecControl` and transfers an outstanding worker to custody, and also cancels
any provider redispatch Session started inside that poll. Repeated signals are idempotent. Keep the
actual supervisor evidence if acquisition raced the latch. The post-poll check cannot make an
already-started request or process disappear. A finished turn keeps its committed answer. Preserve
any request-end observation frozen by cancellation.

Charge one cumulative monotonic 300 s to provider and other non-execution work during the
shell-aware drive, including soft-cap handling and synchronous redispatch work. Pause only for the
installed execution worker through terminal result consumption, then resume the remainder.
Specifically, `Session::poll_execution_result` joins and immediately redispatches inside one poll.
Whole-poll timing, `Session::streaming()`, the persisted trace and child exit duration cannot
identify that split. If needed, expose only monotonic worker-install and terminal-consumption
timestamps from the existing Session boundary to this driver, with no wire or log change. Keep host
work after terminal consumption chargeable, even in the same poll. Check expiry before and after
transitions and cancel an open turn before reporting timeout. Ctrl+C observed with expiry wins.
Preserve the independent 120 s command default, 600 s clamp and native grace, drain and reclamation.
Leave the legacy driver deadline in place for shell-off asks, generation and daemon. Synchronous
filesystem/credential/provider setup and stdout writes can delay observation of a stop. These wait
budgets are not a guarantee of total process time.

**Use B3 completion and D recording as the authorities.** Resolve `recording::Setting` before
creating the Session and attach through the existing Driver before the first provider request.
Effective SHELL enables the default even without an execution or an attachment. Shell-off asks,
NEED-only asks and `-c` default off. Preserve `--log`, nonblank `GEV_AI_LOG_DIR` precedence, blank
`log_dir` opt-out and the existing unresolved-destination warning for an explicit request. Keep D's
async writer, private storage, secret revision checks, attempt/start/end claims, late amendments and
loss accounting. Shell results continue to be produced at Session poll or the custody waiter. The
host contributes B3 health through D's existing structured shutdown projection. Preserve provider
request bytes. No second producer, spill or dependency on recording health for execution.

Use the existing bounded `Diagnostics` writer even with recording disabled for the shell-aware
route. Route announce, freshness/refusal/terminal notes and recoverable panic-hook output through
fallible, nonblocking submission. Keep any scoped hook generic and bounded, with no panic payload,
custody access or blocking fallback. Project dynamic detail through Session's registered-secret
boundary and escape control characters, newlines and bidi overrides before clipping. Use fixed or
withheld text where a safe field is unavailable. Report malformed/refused attempts and execution
completions from their typed outcomes, with bounded reason, IDs, safe dialect/cwd where available,
exit or signal, duration, capture and cleanup uncertainty. Preserve late terminal facts via
retirement. Keep raw command/output, environmental data and credentials out of the diagnostics.
Diagnostic loss does not change authorization or custody status.

Consume B3 finish on every post-bind path before emitting the answer. Use the single monotonic 3 s
budget for shutdown and retirement. Cancel only an open turn, close admission via one Session
shutdown call or use the concrete executor when delegation definitely never occurred, and reconcile
late holds, charge, failures and deposit publishers. Read publishers before the final
charged-resource view. Keep returned `Outstanding` sticky. Positive `Drained`, no hold or ownership
failure, zero deposit authorities and no charged rows are required for clean exit. Snapshot lock
acquisition relies on the accepted short-critical-section assumption and is outside the explicit
wait bound. Keep the urgent stderr summary capped at eight rows and 4 KiB and offer all unresolved
rows to D's bounded structured queue. Seal both queues before waiting on the shared 100 ms final I/O
window. Keep registry, retirement, final I/O and stdout/process latency measurements distinct. [B3
finish](../cli/src/embedded/finish.rs) · [Health projection](../cli/src/embedded/health.rs) ·
[Diagnostic sink](../cli/src/embedded/diagnostics.rs) · [Recording](../cli/src/recording.rs) · [D
evaluation](../tasks/archive/evl-se3-d-e1-1224-1632.md)

Carry B3 `Completion` to the ask's delivery boundary and consume it once with `deliver`. The legacy
`Result<String, i32>` projection would lose a committed answer on status 3. Deliver only that answer
to stdout, with the existing trailing newline rule, after shutdown. Record the original turn outcome
independently. Status precedence is **3** unresolved or unconfirmed shutdown, **130** clean user
interruption, **1** clean provider/driver/turn-timeout or detected answer-delivery failure, **0**
clean final answer. A nonzero command exit goes into the execution result and subsequent provider
observation. Usage remains **2** before ownership. Update `gev --help` and the README CLI exit
contract with the production hookup.

**Preserve the observation boundaries.** Keep turn start (`Dispatched`), ordered `TurnEnded` or
explicit stop and daemon completion/release, plus `RequestSnapshot` start/end, timing and optional
provider usage keyed by session, turn and request. Capture same-poll end/start before the next
drain, including cancellation and zero-token replies. Preserve `DiscardedNeed` → `Fetched` and
`DiscardedShell` → typed refusal or `live_dispatch`, paired to `ExecutionCompleted` or B2 retirement
using dispatch identity as well as execution ID. Preserve revision-checked descriptions and the
existing redacted, lossy progress mailbox independent of the reliable terminal channel and of
recording. Keep the null progress sink. Synchronous NEED exposes the pair after retrieval. Daemon v8
has no separate per-request start frames or steering, and Session has no in-turn steering API. Later
steering would hook the existing redispatch boundary while preserving turn identity, budgets,
capability snapshot and request ordinals. C needs no renderer, Git change tracking, gevh
integration, new logging infrastructure or unrelated refactor. [Observation
contract](SE3-B-IMPLEMENTATION-PLAN.md#incremental-observation-contract-across-b) · [Session
snapshots](../ai/src/session/observation.rs)

## Development gates and E handoff

- Exercise the test-only composition first. After the launch eligibility, ownership and safety
  proofs pass, connect the ordinary embedded ask in C and run the normal production binary against
  the local provider fixture. With explicit SHELL, prove a harmless command runs and its result
  reaches the follow-up request. Repeat with redirected streams. With default configuration,
  prove zero executions and zero execution-unavailable diagnostics. With SHELL enabled and the
  scope ineligible, prove zero executions, a bounded unavailability diagnostic even without a
  proposal, and the typed refusal when a proposal arrives. Keep a plain final answer on the
  fallback route.
- Extend `cli/src/tests.rs` and `cli/tests/se3_embedded.rs` at the real driver/owner seams. Use
  blocking local provider fixtures, an injectable monotonic clock and isolated subprocesses for
  signals, the anchor, setup and injected faults. Prove zero requests on both directions of an
  effective capability edit before send, default equivalence, freshness after bootstrap and before
  cap retry, and committed behavior after edits. Change an unrelated credential name before send and
  prove the prepared scope cannot leak it. Exercise disabled, enabled-but-unattached,
  malformed/mixed NEED and SHELL, autonomous redirected/piped execution, repeated IDs across
  Sessions and repeated command text within a turn. Correlate markers, actual request bodies, safe
  identities and final-only stdout. Prove zero executions in `-c`, daemon and editor, and preserve
  the delegation inheritance contract and `cli_delegate::the_cli_source_never_invokes_a_shell`.
- On the available native hosts, verify setup restoration and launch exclusion, rrg pipe/EOF, native
  case and `=C:` controls, excluded PATH/GIT_PAGER, venv preservation, malformed ordinary entries,
  transport limits and immutable scope across environment mutation and stale path checks. Exercise
  physical Ctrl+C in a real terminal before acquisition and during execution, plus process
  signal/control-event fixtures for silent provider, redirected streams, transfer and same-poll
  redispatch. Generated Windows events support automation. They do not substantiate physical
  keyboard or console-host coverage. Use gates for repeat Ctrl+C, interrupt-versus-timeout, a >300 s
  worker pause under a fake clock, failed emission, recovery at the boundary, shutdown and handler
  restoration. Include clean, unsettled, late-deposit and reportless outcomes, partial/closed
  stdout, closed or stalled stderr and recording, and assert independent exit status, original
  outcome and cleanup evidence. Check D's default and overrides with no command, plus loss/privacy
  and the shared flush window during real execution.
- Run `cargo test --locked --manifest-path ai/Cargo.toml --all-targets` and the same CLI command
  with `cli/Cargo.toml`. Include `se1_shell_*`, `se3_a_admission` with test-support, `se3_embedded`,
  the launcher detector and a normal CLI build without test-support. Run the relevant native Unix or
  Windows supervisor suites on available native hosts. Check the editor build and affected
  regression tests through its existing Session path. Compare failures with exact baseline evidence
  and fix confirmed regressions. D's Linux delegation ETXTBSY has historical test-reliability
  evidence. The registry-lock assertion has a possible test synchronization race and an unresolved
  occurrence. A passing rerun is not a classification. Keep these findings visible if they recur.
  Record exact candidate SHA, commands, native host and evidence, limitations and independent
  evaluation before requesting acceptance. [D delegation
  findings](../tasks/archive/evl-se3-d-e1-1224-1632.md#10-the-two-unexplained-linux-delegation-failures)
- SE3-E repeats the production-route verification on the final candidate and owns the remaining
  A/B/D macOS verification, C's macOS ARM64 and Intel coverage, the exact-candidate cross-platform
  matrix, authorized real-provider smoke and release acceptance. Preserve the accepted platform
  limitations and report remaining coverage gaps as such.
  Leave any route without a defensible launch/ownership path unattached. Local native evidence and
  independent evaluation remain C development gates.
