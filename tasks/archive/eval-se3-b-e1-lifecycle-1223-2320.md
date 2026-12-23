# SE3-B-E1 — Independent evaluation of consolidated SE3-B

Agent: Hana. 2026-12-23 (CST). Evaluation only: no implementation
changes, no CI dispatch, no merge, no D.

## Accept

Branch `feat/se3-b-lifecycle`, baseline
`e34ff45b1ad8b2f09352aaa183577bb9e30e9256`, tested B3
implementation `26d720fd2b1bcae1a10a35b047c86bac1eb7d089`.
Fetched tip `55fab10` is one archival commit past the
implementation (B3 record moved to `tasks/archive/`); verified by
diff that it changes no code, so `26d720f` is the exact evaluation
revision. Contract: `docs/SE3-B-IMPLEMENTATION-PLAN.md`, with
master plan, SE3-A invariants and B1–B3 records consulted.
Consolidated code inspected, not merely the reports. Independent
targeted runs here: ai observation/prompt/timing filters 10/10,
`worker_custody` 7/7. Native Windows+Linux evidence at `26d720f`
is implementation-reported in the B3 record; macOS was unavailable
there (carry to E). No full suites repeated.

## B1 — dispatch and removal: clean

Approval machinery is completely gone (zero hits for
PendingApproval/ApprovalRequest/APPROVAL_POLICY/AwaitingApproval/
ApprovalRequested/ExecutionDenied/deferred outcomes/approve/deny
across ai/cli/tui; remaining "approval" is credential-store
consent and extension environment approval). Prompt is autonomous,
disabled bytes preserved, historical denied log row kept as a
literal fixture with no new producer. `turn_capabilities` is
committed at send and consulted through every redispatch, never
re-read from mutable config; freshness gate untouched.
`finish_shell_request` pins executor, IDs, command, shell, cwd,
filtered environment (credential exclusions last), clamp, secret
snapshot/revision, then starts the worker synchronously via
`thread::Builder`; handle/receiver/ticket/hold/description install
together only on spawn success, so malformed/refused/spawn-failure
paths publish no description and make no native call. All refusals
route through one attempt record with scrubbed static reason;
backend busy stays inside `execute` as `spawn_failed`. Busy guard
refreshes custody immediately before dispatch, including same-turn
after incomplete cleanup, and never takes an existing holder.
Request ordinal increments once per logical request; timing/usage
freeze before finish/redispatch, missing stays unknown, late facts
cannot contaminate the next request. Driver captures observation
boundaries after poll before emit; description is redacted whole
before escape/clip, 1024/512-byte bounded, stale secret revision
withholds. Daemon v8 vocabulary unchanged. Minor: busy-vs-bad-cwd
refusal reason labelling; one-new-request check is debug_assert
backed by verified single-dispatch structure.

## B2 — retirement and joining ownership: clean

Waiter is prearmed before worker spawn; failed arm refuses before
worker creation; ticket lives outside `ExecHandle`; the channel
carries no handle and disconnect is the sole terminal instruction.
Offer vs waiter-failure is serialized on the slot lock with exactly
one retained owner; offer-guard completes publication on unwind;
only Offered→Joining claims, join outside locks, one join, one
publication, one `execution_end` writer per path. Direct Drop
signals, transfers and retains unconfirmed evidence without joining
or shutting down. Last-observer release indexes an in-flight Weak
entry (owns no worker) or a retained failure root; a dead Weak is
never read as success. Retained store is process-lifetime, keyed by
DispatchId, evidence-only in public view, refuses abandonment, and
fences attach/replacement. Cancellation is ID-checked and
idempotent; poll checks `is_finished` before taking handle/receiver;
post-send panic preserves the delivered result and forces cleanup
unconfirmed. Waiter exits on disarm or after one join plus one
bounded recovery pass — no polling, no idle thread. Deterministic
gated tests cover entry/offer/claim/publication in both observer
orders, unwind both sides, fixed registry call counts, and a
subprocess fault matrix at every boundary.

Low observations: waiter `observe` does not take the refresh lock,
so waiter and surviving watch could both acknowledge a releasing
row — harmless under SE3-A idempotent-ack invariant. While a
Session still holds its watch, cross-Session fencing relies on host
exclusivity plus A reserve arbitration (by plan); replacement
safety therefore depends on B3/owner discipline — carry to D/E.

## B3 — bounded finish: clean

`finish(self)` consumes the owner; `run_bound` is the only path and
maps attach/operation panic or refusal into the single finish.
Owner holds the concrete executor Arc before attachment, so partial
initialization shuts the retained Arc down directly. Delegation:
attached `Some` is final, definite `None` alone permits direct
fallback, unwind marks uncertain with no retry — never both paths.
One 3 s monotonic budget covers retirement, delegation (remaining
time passed once, including zero; fake-clock cases pin 0 ms and
2 ms) and snapshot polling. Sampling reads hold/reports/failures,
then pending deposit authorities, then resources — pending before
the final charged scan. Clean requires positive Drained, Ok(0)
pending, no uncertainty, zero rows; Outstanding is sticky through
later recovery. Exit precedence 3 > 130 > 1 > 0 with answer written
once and original status preserved; child exit alone yields 0.
Diagnostics capped at 8 rows / 4 KiB with allowlisted errors,
escape-before-clip; writer is a detached thread on a private
non-inheritable stderr duplicate with one shared 100 ms
acknowledgement window separate from the custody budget. No
production attachment: no `EmbeddedOwner` reference outside the
embedded module, test-support is dev-only. Watchdog subprocess
matrix asserts exact stdout/stderr/status, one shutdown, zero
abandons, and ≥2.9 s budget consumption for running cases.

Low observations, all fail-closed: `progressing()` excludes
charged-but-disposing rows with no hold, so finish may exit 3
instead of spending budget on disposal settling; tokenless hold
plus real-token row can double-count diagnostics; snapshot lock
acquisition sits outside the time bound (short-lock assumption,
state it for C); Unix one-shot claim burns on bind failure, so C
must not design retry-after-bind-failure. Upper-bound deadline
assertions (≤5 s / ≤1 s) are loose, partly compensated by
fake-clock and full-pipe lower bounds.

## Cross-slice and SE3-A preservation

No race found permitting premature executor reuse, lost ownership
evidence, duplicate shutdown or false settlement: B2's retained/
in-flight index feeds B3 health even with no surviving watch; B3
samples pending before resources and requires positive Drained;
replacement requires no hold, Ok(0) pending and no charged rows
under exclusive host control. A admission/deposit-authority
invariants untouched in substance (custody changes are shutdown
snapshot/probe only); O3 shutdown-vs-reserve/bind gates are
deterministic. Ordinary Q&A, daemon (test-only diff) and editor
behavior preserved; no protocol change, no shell attachment.

## Windows inherited-environment rejection

Verified mechanism, production integration concern for C, not a B
defect and not merely fixture-specific. The validator
(`ai/src/exec/windows/transport/encoding.rs:76-112`, pre-existing
at baseline) rejects any environment name containing `=`, refusing
before acquisition. Windows per-drive variables (`=C:` style,
created by cmd on drive changes) have exactly such names and appear
in `std::env::vars_os()`. B1's `build_child_environment`
(`ai/src/exec/mod.rs:1100`) does not filter them, and the scope
environment is host-supplied (`ai/src/session.rs:2131` consumes
`scope.env`). B has no production attachment, so nothing breaks
today; but if C builds the scope environment from `vars_os()`
unfiltered, every shell command on an affected Windows host fails
closed as spawn_failed. That is the recurring B1/B3 test failure
(six tests, cured by an allowlist) reproduced in production form.
Obligation for C: filter `=`-prefixed/per-drive names when
constructing the scope environment (or in `build_child_environment`)
and add a native fixture with such a name present. Unresolved only
in that the exact offending name in the implementer's environment
was not recorded; the mechanism and code path are verified.

## Obligations carried forward

- **D:** consume structured `Completion.health`, not stderr text;
  isolate all logger I/O and final drop; full transferred-result
  normalization and nonblocking logging; cross-Session fencing
  discipline noted in B2.
- **C:** filter per-drive environment names (above); no retry after
  Unix bind failure; route all diagnostics incl. panic hook through
  the bounded writer; wire answer/status/health projection, help
  text, interrupt latch and terminal restoration; repeat freshness
  gate after slow setup/cap retry; state the snapshot lock-wait
  assumption; preserve cumulative non-execution waiting and pause
  for dispatched execution.
- **E:** macOS native B1–B3 matrix (absent in B evidence);
  tighten deadline upper-bound assertions if cheap; full milestone
  CI at the exact candidate.

Hosts remain disabled; no production shell attachment.
