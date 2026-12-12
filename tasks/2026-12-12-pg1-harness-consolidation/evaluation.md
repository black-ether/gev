# E1 — 2026-12-12

**Verdict** `not-yet`

Evaluated implementation `9fe3fbd` on `cli-daemon-g1` (documentation
handoff `a582d4e`; pre-PG1 code at plan commit `44ad160`). One blocking
finding: credential resolution now runs before logger creation in both
hosts, so a log directory that cannot be created causes credential
access that previously never happened. Everything else probed —
complete log payloads, stdout/stderr, provider requests, the editor's
`AnswerSink` adoption, the `gevcard` test failure, and CI — verifies
clean. The full test matrix was not repeated; the checks below are
targeted pre/post probes (Linux, debug builds of both revisions,
deterministic local provider stub) plus code inspection.

## Blocking finding

### Credential resolution precedes logger creation (CLI and editor)

Before PG1, both hosts created the logger first and resolved keys only
after creation succeeded:

- CLI `attach_cli_logger`: `AiLogger::create` failure returned the
  `--log` warning with no key resolution for logging.
- Editor `ai_log_ensure`: `AiLogger::create` failure returned silently
  with no key resolution at all.

After PG1, `bootstrap_logger` takes the secrets and the
`session_start` record as already-resolved data, so both hosts resolve
first and create second. When creation then fails, that resolution was
pure waste — and for `auth = "stored"` it is not side-effect-free:
`resolve_key_live` / `resolve_provider_key_live` read the credential
envelope from the store, and the keyring backend's `get_secret` can
prompt for unlock/consent (the `Denied`/`Cancelled` outcomes exist for
exactly that). The result is discarded via `into_key()`, so a cancelled
prompt is swallowed and the actual send resolves — and may prompt —
again.

- CLI, measured: stored provider, file backend, uncreatable log
  directory (a regular file as the log path's parent), `strace` count
  of `gevcard.toml` read opens: pre-PG1 **2**, post-PG1 **3**. With a
  creatable log directory both revisions read it 3 times, and
  stdout/stderr/exit are identical in both cases — the extra read is
  the only difference, and it is exactly the logging resolution
  happening before the failure is known.
- Editor, by code inspection: on creation failure the panel now
  resolves **every** configured provider's key plus the current
  config's key twice (`secrets.push(ai_key_for(&cfg))` and the
  `key_present` check), where before it resolved none. Because the
  logger never attaches, every panel open repeats this. A user with
  several stored providers and an unwritable configured log directory
  can be prompted for credentials they are not using, merely for
  opening the panel.
- The close-out's ordering note covers only the editor and calls the
  change behavior-neutral because "key resolution is read-only".
  Read-only is not side-effect-free for a keyring, and the CLI changed
  the same way. This breaks PG1's behavior-preserving contract (R1:
  preserve current behavior and logging semantics) on the send path,
  which is why it blocks rather than defers.

Fix direction (implementer's group, tagged `(E1)`): restore
create-first ordering in both hosts — e.g. `bootstrap_logger` takes a
closure that produces the secrets and record, invoked only after
`AiLogger::create` succeeds, or the helper splits into create +
finish. Regression evidence should pin that the creation-failure path
performs zero credential resolutions (a counting store or an
uninvoked closure) for both hosts, while the success path still
registers secrets before `session_start` is written. Re-evaluation
then covers only that delta.

## Verified findings

### Complete log payloads, not just event kinds

14 scenarios run against both revisions with the same root path and
provider port: embedded normal, NEED fetch, always-NEED (fetch cap,
retained NEED, final NEED text printed), empty answer, provider HTTP
500, refusal (env key unset; no model), unavailable log directory,
unconfigured log directory, no `--log`, SIGINT cancellation
mid-stream, and daemon warm normal / NEED / unavailable-log-directory
(daemon providers are `auth = "none"` only, as before). Comparison
covered stdout, stderr, exit code, provider request path/body/auth
header, and the complete normalized log tree (`events.jsonl` plus
`payloads/` sidecars), normalizing only `ts`, `session_id`, `*_ms`,
and `*_at` fields. **All 14 are identical pre/post**, including key
order in the serialized payloads.

- `session_start` is field-for-field identical: `host: "gev-cli"`,
  provider/base_url/model, `api_key_env`, `auth`, `key_present`
  (true for the env provider, false for the daemon's `none`
  provider), `system_prompt_extra` with its unredacted character
  count, `context_policy`, `request_params`, `soft_cap_tokens`,
  `max_fetch_rounds`, `log_dir`, `gev_version`.
- Credential redaction holds end to end: the fixture secret was
  planted in the system-prompt extra, the question, the model's
  answer, and the provider's error message. It appears in no log
  file in either revision; `[redacted]` markers and the `redactions`
  counts match (e.g. `session_start` carries `redactions: 1` from the
  system-prompt extra in both).
- NEED sequences match in full: discarded-NEED retrieval rounds,
  the retained-NEED cap path (6 requests), and the final answer on
  stdout with no NEED text leaking. Empty answer and provider error
  produce identical stderr notices and exit 1. Both refusals are
  refused before the driver attaches a logger in both revisions (no
  log session, zero provider requests, identical wording).
- Cancellation: SIGINT mid-stream kills both revisions identically
  (signal exit, no stdout, log stops after `request_start`). The
  unavailable/unconfigured log-directory warnings are byte-identical,
  and the ask proceeds without logging in both.

### Editor `AnswerSink` adoption

By code inspection of `ai_panel.rs` plus targeted tests:

- The sink is fed every outcome first in `ai_apply_outcome`, and the
  only dispatch site (`ai_send`) resets it on `Dispatched`. Outcomes
  are only applied from `poll_ai_events`, so no outcome of the new
  turn can land before the reset. Cap-warning and refusal returns do
  not reset it, matching the pre-PG1 proposal lifetime; the next
  dispatched turn always resets before any outcome is read, so a
  stale committed answer is never consumed (`ai_note_proposal` is
  only called from a `Final` completion, which overwrites
  `committed`).
- NEED follow-ups stay in the same turn and the same sink:
  `DiscardedNeed`/`RetainedNeed` clear pending exactly as the
  transcript entry is dropped/retained, so a Final proposal text
  contains only the final reply — the same string the old
  answer-entry read produced, since entry text and sink pending
  accumulate the same deltas and nothing else mutates entry text.
  `Notice` outcomes are terminal in the session (error, empty,
  mid-turn refusal), so no notice-then-Final sequence can split the
  entry from the sink. An empty reply completes as `Empty`, never
  `Final`, so the sink cannot commit an empty proposal text the old
  code would have skipped.
- Cancellation leaves pending uncommitted and clears no proposal,
  as before; the next dispatch resets. Multi-turn: each dispatched
  turn starts a fresh sink and supersedes the pending proposal.
- Targeted editor tests pass on the implementation revision (6/6):
  A8i auto-land, NEED-then-code-block auto-land, new-send supersedes
  pending proposal, NEED fetch loop, cancel with partial answer,
  cancel during a NEED round's second request. The 5 new gev-ai PG1
  unit tests (sink disposition table, `session_start_record`,
  `bootstrap_logger` redaction) also pass.

### `foreign_owner_and_denied_directory_as_nobody` failure

Reproduced and explained; not a PG1 regression and not blocking. The
test requires root and drops to `nobody` via `setpriv` to execute a
copy of the test binary from `TestDir` under `std::env::temp_dir()`.
Actual failure, identical on pre-PG1 `44ad160` and post-PG1 `9fe3fbd`:

```text
nobody setup child failed: setpriv: failed to execute
/home/hatch/workspace/tmp-big/gev-gevcard-test-<pid>-nobody-0/gevcard-test-bin:
Permission denied
```

Cause: with `TMPDIR=$HOME/workspace/tmp-big` (the implementer's
setting for the gev-cli payload tests), the temp dir sits under
`/home/hatch` and `/home/hatch/workspace`, both mode `2770`
root:nogroup, so `nobody` cannot traverse to the copied binary. With
`TMPDIR` unset (`/tmp`, world-traversable) the test **passes on both
revisions**. The correction note's explanation — environment-sensitive
because the VM runs as root — is wrong in mechanism: root is what the
test requires, and it works as root; the sensitive variable is
`TMPDIR` parent accessibility. Practical consequence for this VM:
gev-ai and gev-cli want different `TMPDIR` settings (default `/tmp`
for gev-ai's nobody test; home-disk for gev-cli's payload tests), so
a single exported `TMPDIR` cannot satisfy both suites here. A dated
correction to `notes.md` would keep the record straight; the test
itself needs no change for PG1.

## Remaining uncertainties

- Windows/macOS behavior rests on CI (below); no hands-on editor
  session was run, so interactive A8i auto-land beyond the test
  suite is unverified, as the close-out already states.
- The keyring prompt in the blocking finding was not reproduced on
  this Linux VM (no keyring service); it rests on the measured extra
  credential read, the editor's resolution count by inspection, and
  the keyring backend's `Denied`/`Cancelled` outcomes. The file and
  env backends show no user-visible difference.
- Daemon cold/warm fixture equivalence was probed for warm
  normal/NEED/log-failure only; the implementer's full
  embedded/cold/warm fixture run was not repeated.
- A refusal raised inside the driver after a logger attaches is not
  reachable through the CLI probes (the CLI pre-checks refuse first,
  identically in both revisions); notice/empty/error disposition
  equivalence is covered instead.

## Verification

- CI run 48953539769 verified directly: 12/12 jobs succeeded (test,
  installer, and lifecycle on Windows, Ubuntu, macOS 15, and macOS 15
  Intel) at exact head `9fe3fbdaa938341ab2d61dbab5fbd1c6d21bdf44` on
  `cli-daemon-g1`. This closes the close-out's pending-CI item for
  the implementation revision.
  [GitHub Actions run](https://github.com/black-ether/gev/actions/runs/48953539769)
- No manifest or lockfile changes in the PG1 diff, so no new crate
  entered the gev-ai or gev-cli closures.
- Production code was not modified and PG2 was not begun. User
  acceptance and any merge remain Jo's decision.

# E2 — 2026-12-12

**Verdict** `accept`

Targeted re-evaluation of the corrective group G2 (implementation
`1fafbdf`, documentation handoff `1393556`), covering only the E1
blocking finding. E1's verified findings carry forward unchanged:
complete log-payload and stdout/stderr equivalence, editor
`AnswerSink` adoption, the `gevcard` TMPDIR diagnosis, and G1 CI.
The full equivalence evaluation and test matrix were not repeated.

## The E1 finding is resolved in both hosts

`bootstrap_logger` now takes a `produce` closure and invokes it only
after `AiLogger::create` succeeds; on creation failure it returns
`None` without invoking the closure. Both hosts moved all credential
resolution inside the closure — CLI `attach_cli_logger` (config read,
`resolve_key_live`, record assembly) and editor `ai_log_ensure`
(every provider key, the current config's key twice, record
assembly). These are the helper's only two call sites. The success
path is again exactly the pre-PG1 order: create → resolve → register
secrets → `session_start`, so redaction registration still precedes
the first written event. The CLI's config `expect` and the editor's
config clone also returned to their pre-PG1 positions after creation.

Regression tests reviewed and executed on the implementation
revision:

- gev-ai `bootstrap_logger_never_invokes_produce_when_creation_fails`
  (uncreatable base under a regular file; closure flag stays unset)
  and `bootstrap_logger_writes_session_start_and_scrubs_secrets` —
  2/2 pass. The success test's record embeds the secret and the
  written `session_start` carries `[redacted]`, not the secret.
- CLI counting-store tests — 2/2 pass:
  `logger_creation_failure_resolves_no_credentials` pins **0** store
  reads and the unchanged "could not be created" warning on the
  failure path; `logger_creation_success_resolves_once_and_redacts`
  pins exactly **1** read, a `session_start` event, the secret
  absent, and `[redacted]` present (the secret is planted in
  `system_prompt_extra`, so this exercises registration-before-write,
  not just record assembly).
- Editor `e1_log_ensure_failure_adds_no_credential_resolutions` —
  passes. The pin is correctly comparative: panel open resolves the
  selected provider's key for its own reconciliation in every
  revision, so the test asserts an uncreatable log directory adds
  **zero** resolutions over the no-logging baseline, a creatable one
  adds the bootstrap's, and the written `session_start` is redacted
  with the secret absent. By inspection the success-path count is
  unchanged from pre-PG1 (providers once, current config twice);
  the test asserts `success > baseline` rather than the exact
  delta, which is the one soft spot in the new coverage — acceptable
  given the closure structure makes the failure path, the E1 defect,
  exact in all three tests.

Independent black-box confirmation, re-running E1's strace probe
against the G2 binary (stored provider, file backend): uncreatable
log directory now reads `gevcard.toml` **2** times, identical to
pre-PG1 (E1 measured 3 on the G1 revision); creatable log directory
reads 3 times, also identical, with identical stdout/stderr/exit in
both cases. The extra credential access E1 measured is gone.

The G2 record corrections also check out: the TMPDIR diagnosis in
`notes.md` now matches E1's mechanism, and the corrected gev-ai
counts (318 G1 / 319 G2) are consistent with the per-target totals
observed here (gev-ai lib 297, gev-cli bin 146 pass + 2 ignored,
gev-editor lib 601).

## CI

Run 48961065043 for exact head `1fafbdf` finished 11/12: the sole
failure is `test (ubuntu-latest)`, in
`extension_tests::extension_help_lists_the_full_lifecycle_and_malformed_forms_fail`,
panicking on spawn with `ExecutableFileBusy` ("Text file busy") —
the freshly copied `gev` binary in the test layout could not be
executed. Nothing in G2 touches extensions, `cli_delegate`, or
binary copying; the same test passed on Windows and both macOS
runners in that run, passes locally on `1fafbdf`, and the immediate
child commit `6e252e4` — an `index.md`-only change, code tree
identical to `1fafbdf` — has run 48961117358 green at **12/12**
(test, installer, lifecycle on Windows, Ubuntu, macOS 15, macOS 15
Intel). That is a flaky-test failure with the required checks
passing on the identical code, not a G2 regression; it does not
block acceptance. A retry-on-`ETXTBSY` in the layout spawn would
retire the flake, as later correction work outside this task.
[GitHub Actions run](https://github.com/black-ether/gev/actions/runs/48961065043)
[GitHub Actions run](https://github.com/black-ether/gev/actions/runs/48961117358)

## Remaining uncertainties

Unchanged from E1: Windows/macOS behavior rests on CI, no hands-on
editor session, and the keyring prompt itself was not reproduced on
this VM — E2 removes the extra resolution that could have caused
it, verified by counting tests in both hosts and by the strace
probe, rather than by observing a prompt.

Production code was not modified and PG2 was not begun. User
acceptance and any merge remain Jo's decision.
