# Evaluation — PG3 session lifecycle and identity

Verdict: **not-yet**. Two blocking findings, both against the
original accepted shared-harness-runtime assessment (§7.1, §7.2,
§9 PG3), not merely against this task's revised interpretation.
Identity unification, protocol compatibility, logging termination
as a file-format property, and PG1/PG2 preservation verified
clean. No production code modified; no PG4 work begun.

Evaluated revision: `fd946d8` (branch head at evaluation:
`8f78e40`, a docs-only CI-record commit). CI run 48995006629
verified directly: 12/12 jobs green at exact head `fd946d8`.
Independent black-box probes ran against a locally built
`fd946d8` binary with a controlled provider stub (Linux).

Terminology used below, kept distinct throughout: **consumer
cancellation** (the host stops consuming; `Session::cancel`
claims the log), **worker termination** (the gev-ai request
worker thread returns and is joined), **transport termination**
(the pump thread exits and the provider socket closes). PG3
bounds the first two. It does not bound the third, and the
assessment's execution-release definition (§7.2: "the worker
has exited, the log is finalized, and the execution slot is
free", with §7.1 requiring "a receive timeout (or an equivalent
worker-abort mechanism) … replacing reliance on the 600 s
global timeout") is not met by redefining the worker to exclude
the thread that owns the HTTP operation.

## Blocking findings

### B1. Cancellation abandons the transport; abandoned transports accumulate without bound

`pump_request` (`ai/src/client.rs`) is a detached, never-joined
thread owning the blocking `req.send` and body line reads. The
session worker polls the cancel flag every 25 ms and returns
promptly; the pump keeps the socket, the cloned config, the
credential string (editor/embedded hosts), the full request
body, and any queued response lines until the provider sends
another line, closes, or ureq's 600 s global timeout fires.
Nothing counts, caps, joins, or observes abandoned pumps.

Measured (provider sends one chunk, then holds the socket
silent; client disconnects to cancel; repeated 8 times):

- Each execution slot released in ~21 ms (admission probe
  granularity) — consumer/worker cancellation is genuinely
  responsive, and the slow-stream path has no new receive
  timeout (`daemon_slow_stream_completes`, 1.2 s chunk gaps).
- After 8 cancellations: **8 provider sockets still open,
  daemon threads 1 → 9, fds 5 → 13, RSS 8.5 → 16.2 MiB**
  (~0.95 MiB retained per abandoned pump). A ninth, normal ask
  was then admitted and completed while all 8 stalled provider
  operations remained live. The single-execution-slot guarantee
  now covers admitted sessions only; concurrent provider
  operations are unbounded (cost, rate-limit, and connection
  exposure included), in the daemon and, via cancel/reset/
  resend, within one editor session as well.
- Cancel **before response headers**: slot released in ~21 ms,
  log finalized with `session_end` last, provider socket still
  open with headers unsent; when headers later arrived the
  pump's failed channel send dropped the response and the
  socket closed. The provider operation proceeded throughout.
- Cancel **before the pump sends**: the pump never receives
  the cancel flag and `req.send` is unconditional. With the
  cancel flag already set before `spawn_request_traced`, the
  worker returned in 0 ms and the provider still received the
  request (1 hit). Any dispatch-then-cancel race can therefore
  start a provider operation the consumer had already
  cancelled.
- Accumulation is not cancel-only: a provider that sends
  `[DONE]` and holds the socket open leaves one pump thread +
  fd per completed ask (4 asks: threads 1 → 5, fds 5 → 9,
  4 sockets open), because the worker breaks on `[DONE]`
  while the pump stays blocked in `lines.next()`. The
  provider-error JSON path has the same shape.

Logging does not represent the remaining activity: each
cancelled session's log ends `request_end(cancelled)`,
`turn_end(cancelled)`, `session_end` while its socket is still
open; `request_end` records `status: null` even though headers
and a partial chunk had arrived, `usage: null`, and duration
to the consumer's cancel claim. Later provider output, usage,
and cost are discarded unrecorded, and no record states that a
transport was abandoned or when it finally ended.
`session_end` is last and exactly once in the file, but it no
longer means the session's execution has ended.

The pump channel is `std::sync::mpsc::channel` — unbounded.
A fast provider can race arbitrarily far ahead of the worker's
line processing, buffering the whole response in memory and
removing the TCP backpressure the previous direct read
provided; a single newline-free line and the non-2xx
`read_to_string` body are likewise unbounded (pre-existing
shapes, now detached).

The documented 2-second bound is an empirical expectation, not
an established bound: the worker test asserts < 2 s, the
daemon release test asserts < 5 s (measured ~52 ms by the
implementer, ~21 ms here), and nothing bounds thread
scheduling, pump accumulation pressure, or the logger-drop
file write that precedes permit release. It also bounds only
worker return / slot release, explicitly not transport
termination (600 s), so stating it as the
cancellation-to-execution-release bound overclaims against
§7.1.

Fix direction (either satisfies the assessment; the choice is
a contract decision for Jojo, not an implementer
reinterpretation): **(a)** a transport with a real abort —
socket shutdown/close from another thread, or an equivalent
worker-abort — so cancellation terminates the HTTP operation
within the bound; or **(b)** an explicitly accepted
bounded-abandonment model: abandoned transports are counted
and capped (admission backpressures at the cap), tracked to
termination, observable, logged as abandoned with their final
outcome, the pump checks cancellation before sending, the
channel is bounded, `[DONE]`/error paths terminate or account
for the pump, and the single-execution guarantee is restated
honestly as one consumer execution plus at most N abandoned
transports. Regression tests must pin repeated-cancellation
accumulation, preset-cancel zero provider requests, and
cancel-before-headers transport state.

### B2. Execution release is still admission-inferred, not observable

The assessment is explicit (§7.2): "execution release must
become observable (an explicit signal or a queryable state),
not merely inferable from the next admission", and §9 PG3
repeats "execution release explicitly observable, not
admission-inferred". The implementation adds no release signal
and no queryable state. The protocol's event vocabulary is
unchanged (`Diagnostic/Dispatched/Engine/Failed/Cancelled/
TimedOut/Finished`); the close-out's own evidence for release
is "the admission probe … (Busy → Ready)" — exactly the
inference the assessment ruled out. Worse, the probe is not
passive: a connection that receives `Ready` has taken the
permit and holds the slot until it disconnects or the 5 s
holder timeout fires, so observing release this way consumes
the thing observed.

Ordering on the wire confirms the three points are not
separately signalled: on the interrupted/refused path
`Finished` (consumer completion) is written **before**
`wait_for_worker`/driver drop/permit drop (release), and the
normal client returns at `Finished` without waiting for EOF;
on the normal path `Finished` is written **after** release.
Refusal paths drop the permit before writing `Finished`.
Session closure is transport EOF after `Finished` — observable
only to a raw consumer that stays connected, and
indistinguishable from daemon death. The lifecycle points are
named in a `serve_client` comment, but the assessment required
observability "documented in the protocol text"; the daemon
module doc does not mention them.

Fix direction: an explicit release signal or queryable state
in the protocol (e.g. a `Released` frame after permit drop on
every path, with the client able to observe completion,
release, and closure as three distinct events in a defined
order), documented in the daemon protocol text, with a
black-box test that observes release without consuming
admission — including after cancellation. If release is to
mean B1's bounded-abandonment state rather than transport
termination, the signal must say which.

## Verified clean

- **Unified session identity.** Daemon events, log directory
  name, and every log record carry one session id (identity
  test + probe frames); editor log carries `session.id()`
  (new editor test); CLI embedded bootstrap passes
  `session.id()` (`fd946d8`). Note the CLI fix landed after
  the G5 close-out commit; the evaluated tree is correct, but
  the close-out was written before the code it describes.
- **Turn identity and numbering.** `<session>/<n>` on every
  daemon frame, distinct from the session id; `turn_seq`
  advances only on committed sends (refusals and cap warnings
  do not consume a number), NEED rounds keep the turn, reset
  does not reuse numbers, and a late-attached logger syncs to
  the session's number. The log records the same turn as
  numeric `turn_id` beside `session_id` (composite identity;
  the field name carries a different type than on the wire).
- **Exactly-once `session_end`, last.** Guarded in `AiLogger`,
  written on drop; asserted in daemon and editor tests and in
  all 8 probe cancellation logs; CLI embedded covered by the
  fixture harness. (Prematurity relative to transport is B1;
  refusal paths create no log at all, yet their frames still
  carry a session id and a `…/1` turn id for a turn that was
  never committed — minor, below.)
- **Protocol compatibility.** Version 3 bump for the envelope
  change; actual-binary stale combinations verified both ways
  (v2 client → v3 daemon and v3 client → v2 daemon): clean
  `incompatible AI daemon protocol version`, zero provider
  requests. The client validates session id and sequence but
  not `turn_id` stability — minor.
- **PG1/PG2 preservation.** Create-first logger bootstrap
  intact (`session.id()` resolves no credentials); daemon sole
  authority, freshness recheck placement, system-prompt field,
  and proxy ownership untouched. Fixture harness re-run by the
  evaluator, pre-PG3 (`ff05590`) vs `fd946d8`, samples 1,
  embedded/cold/warm: provider request fingerprints and log
  event-kind sequences identical in all modes (9 shapes, 9
  logged sessions each). The close-out's "pre-PG2 binary"
  baseline names no revision or sample count, and the script
  compares only body hashes and sorted log-kind sequences —
  not stdout/stderr beyond its assertion, identities, payloads,
  refusals, or cancellation — so it supports the equivalence
  claim only within that scope.
- **Counts reconciled.** Editor: PG2 total 626 = 601 lib + 25
  integration; PG3 adds one lib test → **602 lib + 25
  integration = 627**, matching CI on all platforms; the
  close-out's "602 pass (lib)" is accurate but lib-only.
  gev-ai 320 is the Ubuntu total (297 lib + 23 integration;
  macOS 318, Windows 317 by cfg); gev-cli bin 150 + 2 ignored
  (Windows 149 + 2), `cli_pipes` 30 on Unix / 25 on Windows.
  CI run 48995006629: 12/12 at exact `fd946d8`.

## Minor / incomplete against the assessment

- The §9 PG3 done-when also asked for the daemon refusal/lock
  messages noted in the G1 evaluation to be aligned while the
  serve path was open. The `asking …` ordering was fixed in
  PG2; the second-daemon lock error still surfaces
  `acquire_open_lock_guard`'s "another gev process is updating
  this file" text. Untouched by PG3, undisclosed in the
  close-out.
- Code comments claim a slow stream "is waited on
  indefinitely"; the 600 s global timeout still terminates a
  legitimate generation that runs longer. Pre-existing, but
  the PG3 wording should not overclaim it.
- The task index carried `evaluation: not-yet` before any
  evaluation existed (Flowork grammar: `pending` until the
  evaluator rules). This evaluation now makes the value true.
- Editor session closure is verified through the model-drop
  test seam, not by driving the real binary to quit (disclosed
  in the close-out; accepted as a limitation, not a finding).

## What re-evaluation needs

Corrective groups tagged `(E1)` addressing B1 and B2 (the
minor items may ride along), each with regression tests as
specified above; re-evaluation covers only that delta plus
CI at the corrective revision. PG4 remains not begun: B1/B2
are precisely the identity/completion prerequisites PG4/PG5
inherit, so building persistence on the current release model
would bake in the ambiguity.

## Evaluation E2 — G6 cancellation investigation and G7 plan

Verdict: **not-yet**. The recommended mechanism (reqwest +
rustls + current-thread Tokio on the existing worker thread,
http1_only, redirect mapping, pre-dispatch cancel check) is
independently reproduced: genuine local transport termination
at every cancellation phase including connection
establishment, provider-observed socket closure at the cancel
point, repeat-cancellation resources return to baseline, slow
streams complete, proxy/TLS/credential-origin behaviour
preserved with the recorded plain-http proxy delta. Process
isolation also terminates genuinely but is the larger
architectural change; bounded abandonment remains rejected
under R2.

Blocking: (B1) the record's claim that transport-level
cancellation "is not available on the pinned ureq stack" is
overbroad — an unversioned custom-connector shutdown
mechanism terminates every phase except TCP connect/DNS
establishment and was not evaluated, so the dependency
decision is not yet informed; (B2) the G7 plan does not pin
client lifecycle/pooling, connect/total timeouts, exact
reqwest features/versions (gzip/system-proxy/roots change
behaviour silently), cancel-outcome status/partial facts,
error-text mapping, line/error-body bounds, transport scope
(discovery/update ureq), or the cancel-wakeup integration;
(B3) the Released design does not specify Busy/pre-request/
disconnect/write-error paths, Finished timing, or v4 client
semantics, and G7 does not fix the cancel-then-readmit test
that fails ~7/40 locally and caused CI 10/12 at cba648f on
code identical to fd946d8.

Corrective path: amend the G6 record (B1) for Jo's explicit
dependency decision; amend G7 with the B2/B3 pins and
regression shapes. No mechanism change required. G7
implementation and PG4 remain unauthorized until Jo accepts
the amended plan. Full evidence: evaluator's report
(2026-12-13-muse-evaluation-pg3-g6-cancellation/EVALUATION.md).

## Evaluation E3 — G7 corrective implementation

Verdict: **accept**. E1's B1/B2 and E2's B1/B2/B3 are all
addressed and independently verified at the implementation
revision. No blocking findings. Reservations and limitations
are recorded below; none meets the bar of a contract
violation against the amended G7 criteria (R3). Human
acceptance remains Jojo's gate; PG4 was not begun.

Evaluated revisions: implementation `d5f20c4`, documentation
head `5c1e4b5` (docs-only CI record on top; code identical).
CI run 49067829900 verified directly: **12/12 jobs success
at exact head `d5f20c4`** (the earlier run 49066377132 at
`2852371` was 11/12, failing only the Windows transport-error
wording that `d5f20c4` fixes). Local suites re-run by the
evaluator (Linux, per-suite TMPDIR on disk): gev-ai **326**
(297 lib + 29 integration), gev-cli **150 pass + 2 ignored**
(bin) and **91** integration (cli_pipes 32), gev-editor
**627** (602 lib + 25 integration) — every figure matches
the G7 close-out exactly. Two evaluator-environment artifacts
were chased down and are not code failures: the gevcard
`…_as_nobody` test fails only when TMPDIR is not traversable
by the `nobody` child (passes with a correct TMPDIR), and
the two `component_update` tests fail with ENOSPC only when
TMPDIR is the 512 MiB tmpfs (they stage the ~140 MiB debug
image repeatedly; both pass with a disk TMPDIR, 3/3 in
299 s).

### Verified

- **Genuine local transport termination (E1 B1).** The
  detached pump is gone (no `pump_request`/`PumpEvent`
  anywhere). The reqwest future is dropped inside the
  cancel race (10 ms poll, inside the ≤25 ms bound) in the
  send/stream loop; response and client are dropped on
  cancel, `[DONE]`, error and completion. In-repo pins pass
  and were re-run by the evaluator: preset cancel sends
  zero provider requests; cancel before headers and during
  silent/partial streaming closes the provider-side socket;
  `[DONE]`-held-open closes; repeat-8 cancellations return
  threads/fds/sockets to baseline (ai_client 12/12 across
  10 consecutive evaluator runs). **Black-box, production
  binary:** daemon client killed mid-silence against a
  controlled stub — the provider-side socket closed
  **13 ms after the kill**, a second ask was admitted and
  completed immediately, and the cancelled session's log
  ends `session_end` last and exactly once with
  `request_end` carrying `outcome: cancelled`,
  **`status: 200`** and a real TTFT — the Session::cancel
  claim now records real partial facts (unit-pinned by
  `cancel_after_headers_claims_real_status_and_usage`).
- **Released protocol v4 (E1 B2, E2 B3).** Line-traced in
  `cli/src/daemon.rs`: for admitted request connections the
  order is terminal events → Finished → Released → EOF;
  Finished is attempted before `wait_for_worker` on the
  normal, interrupted, timed-out and refusal paths (one
  shared post-drive block); Released is attempted only
  after worker termination, driver drop (log finalized) and
  permit drop, and only if Finished was delivered; cleanup
  is unconditional and Released delivery is best-effort.
  Busy and pre-request disconnect/timeout carry no envelope.
  The v4 client decides the outcome at Finished, waits a
  bounded 5 s for Released/EOF, treats EOF/timeout without
  Released as release-unobserved without discarding the
  outcome, and treats EOF-before-Finished or
  Released-before-Finished as protocol failure. Stale
  v3/v4 combinations refuse cleanly both ways with zero
  provider requests (both directions pinned). The daemon
  module doc states the lifecycle normatively. The in-band
  cancel order test passed 5/5 evaluator runs; the identity
  test asserts `session_end` is already logged when
  Released is observed. No Busy-to-Ready inference remains
  as a release signal anywhere.
- **Identity and PG1/PG2 carried forward.** The verified
  PG3 identity work is untouched in substance (G7 diff
  touches it only via the cancel-claim facts). **The
  external fixture harness was re-run by the evaluator**
  against the PG1-era baselines (`pg1-before-*.json`,
  samples 1, real `d5f20c4` binary): provider request
  fingerprints and log event-kind sequences **identical in
  embedded, cold-daemon and warm-daemon modes** — the same
  equivalence E1 established for PG3, now established for
  G7. (Correction to the G7 close-out: the harness script
  is in this repo at `scripts/measure-cli-daemon.py`; only
  the baseline outputs are external. Its "not re-run"
  status is now closed.) Daemon sole authority, dispatch
  freshness recheck, proxy ownership and create-first
  logger bootstrap are unchanged.
- **Contracts (E2 B2).** Timeouts preserved (connect 10 s,
  total 600 s across redirect hops, no receive/inactivity
  timeout; `daemon_slow_stream_completes` passes). Discovery
  and update transport remain on ureq, byte-unchanged.
  Request body bytes and headers preserved, User-Agent
  pinned to the ureq value in code. Stored-auth redirects
  never followed; other auth capped at 10 hops with
  Authorization withheld on every hop and no Referer.
  Proxy fixtures (daemon proxy env, NO_PROXY bypass) pass;
  error mapping names the cause without URL or credential
  (the `d5f20c4` wording fix is exactly the CI-verified
  delta). G4 comment overclaims are corrected.
- **Corrected racy test (E2 B3).** The lifecycle-aware
  replacement passed **20/20** evaluator runs (pre-fix
  reproduction was 7/40 failures).
- **Dependency footprint (R3-accepted trade-off).**
  Manifests match the plan exactly: reqwest =0.12.28,
  default-features off, features rustls-tls-webpki-roots /
  stream / gzip / system-proxy (no socks, native-tls or
  http2); tokio =1.54.1 (rt, net, time, macros); http1_only;
  per-request client, pooling disabled. Lock totals match
  the close-out to the package (ai 212→262, cli 235→284,
  tui 396→441). Evaluator's `cargo tree` (normal edges)
  confirms the lock's `quinn`/wasm entries are **not** in
  the compiled graph, and no openssl/native-tls/h2 crate
  appears in any lock.

### The 307/308 change — verified, with a recorded reservation

The disclosed deviation is real and was verified
black-box by the evaluator: a 307 from origin A produced a
cross-origin POST to B with a **byte-identical body**
(same SHA-256), **no Authorization header and no Referer**,
and the ask completed on B's answer (308 shares the same
code branch). Security reading: the credential never
crosses origins and stored-auth — the default,
credential-bearing path — never follows a redirect at all,
so credential-origin protection is intact. What does cross
is the **request body (prompt content, including any file
content the turn carries)** to an origin the configured
provider chooses by redirect — a new prompt-disclosure
surface that ureq's refusal to follow 307/308 did not have.
The provider already holds the prompt, so the marginal
exposure is delegation to a third party the user did not
configure; for https providers TLS prevents third-party
injection of the redirect itself. Non-blocking and
disclosed, but it is currently **unpinned by any test**
(the stub helper emits only 302). Recommendation: a
307/308 fixture pin (body resent, credential withheld) as a
follow-up group, and a deliberate decision if prompt-body
forwarding should ever be restricted to same-origin.

### Staging cap 128 → 256 MiB — justified, with a reservation

Evaluator measurement: the debug `gev` binary at this
revision is **139.7 MiB** — the debug/test images genuinely
exceed 128 MiB (the update tests stage `current_exe()`,
which must be a real native executable), while release
images are far below either cap (gev ≈ 9.5 MiB,
gev-editor ≈ 49.4 MiB stripped). The aggregate download
bound (MAX_ARCHIVE_BYTES 256 MiB) and expansion bound
(MAX_EXPANDED 512 MiB) are unchanged, and archives are
checksum-verified before parsing, so the raise does not
widen what a downloaded archive can do in total. Reservation:
one shared constant (`MAX_EXECUTABLE`) serves the
downloaded-archive member check, sealing and staging, so a
production archive-member limit was doubled to accommodate
a test artifact; splitting the archive-member cap from the
seal/stage cap, or recording why a single constant is
preferred, is follow-up hygiene — not a blocker.

### Remaining limitations (explicit)

- **DNS-phase cancellation is not guaranteed.** If
  cancellation lands while DNS resolution is in flight, the
  resolver thread may linger after the worker returns; the
  "worker return ⇒ transport terminated" claim does not
  cover the DNS phase. Disclosed in the task record;
  consistent with E2's prototype evidence (termination
  verified at connect establishment and later phases).
  Connection-establishment cancellation likewise has no
  in-repo G7 test pin — it is covered structurally (the
  connect is inside the raced future) and by E2's
  measurements, not by a fixture.
- Windows/macOS async-transport and Released behavior is
  verified by CI at the exact revision (12/12), not by
  evaluator hands-on; the Windows lock-message mapping is
  code-verified only from Linux.
- Code-verified but unpinned branches: Released ordering
  on the TimedOut path specifically, Released write-failure
  best-effort behavior, and the client's release-unobserved
  branch. A non-JSON (garbage-bytes) request frame receives
  no refusal envelope — bare EOF, which the v4 client
  correctly reports as a protocol failure; the S4 wording
  ("invalid request … same order") covers parseable frames
  only in practice.
- Real-provider endpoints, public-root TLS, SOCKS and
  proxy-auth remain unexercised (fixtures only), as
  disclosed. The editor exit path remains verified through
  the model-drop test seam, not the real binary.
- Minor: `ai/src/lib.rs` still describes the client surface
  as "std + serde + serde_json + toml + ureq" without
  mentioning reqwest/tokio.

### Disposition

G7 satisfies the amended acceptance criteria. The
reservations above (307/308 pin, staging-cap split,
unpinned-branch pins) are follow-up hygiene for Jojo to
schedule or waive; they do not reopen B1/B2/B3. PG3's
identity, lifecycle and cancellation model is now sound to
build on — PG4 remains subject to Jojo's acceptance of
this task, not to any further evaluation round.
