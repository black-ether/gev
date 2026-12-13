# Notes

## G1 investigation (2026-12-12)

### Transport cancellation (pinned ureq 3.1.4, gev-ai request path)

Facts, from the ureq 3.1.4 sources in the local registry and
`ai/src/client.rs` (`run_request`):

- ureq exposes **no cancellation handle** for an in-flight call:
  no cancel token, no abortable body reader in its public API.
  Its `Timeouts` are phase deadlines (connect 10 s, global 600 s
  as configured by gev-ai); `recv_body` is a whole-body duration
  deadline, not a per-read inactivity timeout — setting it short
  would terminate legitimate long generations, which R1 forbids,
  and no per-read timeout exists to set.
- gev-ai's worker (`run_request`) sends the request on a worker
  thread, then reads the SSE body line by line
  (`BufReader::lines()` over `resp.into_body().into_reader()`),
  checking the shared cancel flag before and after each line
  read, and on `tx.send` failure. While the provider streams,
  cancellation latency is one line arrival. While the provider is
  **silent** (before headers during `send`, or between chunks),
  the worker is blocked inside a socket read bounded only by the
  600 s global timeout. `Session::cancel` is prompt host-side,
  but daemon execution release (`wait_for_worker` → permit drop)
  waits for the worker, so today's cancel-to-release bound in
  daemon mode is up to 600 s against a silent provider.
- The non-2xx path (`read_to_string`) and `list_models` share the
  blocking shape but are not the session streaming path; the fix
  targets the streaming read.

Selected mechanism (G4): a **line pump** inside the request
worker. A pump thread owns the body reader and forwards each line
(or the terminal read error / EOF) over a channel; the worker
waits with a short receive timeout, checking the cancel flag
between waits. On cancel the worker returns the cancelled
outcome immediately and drops the channel; the pump thread then
exits on its next failed send, or remains blocked in the read
until the provider sends, closes, or the existing 600 s global
timeout fires — it owns only the response body, holds no session
state, and is never joined. Execution release (worker return →
session free → daemon permit drop) is thereby bounded by the
poll cadence plus scheduling, independent of provider silence.
Rejected alternatives: a body receive timeout (kills legitimate
slow responses — explicitly excluded by R1); replacing the
transport (out of scope, new dependencies); closing the socket
from another thread (ureq exposes no socket handle).

### Identity wiring (starting facts for G2)

Session-id minting points today:

- `AiLogger::create` (ai/src/ailog.rs) mints its own id
  (`new_session_id()`), names the log directory with it, and
  stamps it on every log event. Hosts get it only via
  `logger.session_id()`.
- The daemon's `EventSequence` (cli/src/daemon.rs) mints a
  **different** id per connection; runtime events carry that one.
- gev-ai `Session` has **no identity of its own**: it receives a
  logger via `attach_logger` and uses the logger's id
  implicitly. Turn numbering exists in the session's log
  bookkeeping (`log_turn_seq`, incremented per send; log records
  carry the turn number), but no turn identity reaches runtime
  events.

Consumers: CLI `attach_cli_logger` and the editor's
`ai_log_ensure` both create the logger through the shared
`bootstrap_logger` (PG1) and attach it to the session; the
daemon's driver attaches the same way inside `drive`. The
unification point is therefore: Session owns the id (minted at
construction; a host that must speak before the session exists —
the daemon, whose refusal events precede driver construction —
mints the connection id and hands it to the session, which
adopts it), logger creation takes the session's id, daemon
events take the executing session's id, and the turn identity
(session id + the session's turn sequence) rides the daemon
event envelope and the log's turn records.

## G6 (E1/R2) cancellation architecture investigation (2026-12-13)

Method: source inspection of the pinned stacks plus controlled
prototypes (`~/workspace/pg3-cancel-proto/`, one binary:
behavior stub + four mechanism clients; raw results in
`results.json` there). The stub logs provider-side socket
closure with timestamps; clients self-sample /proc threads,
fds, and RSS after a settle window. Phases: cancel before
send (flag preset), before headers (provider delays headers
5 s), during silent streaming (one chunk then silence), after
partial output (two chunks then silence), after [DONE] with
the connection held open, plus a slow legitimate stream
(chunks 1.2 s apart) and 8× repeated silent cancellations in
one process. "Worker return" is when the request worker
thread finishes; "transport closure" is when the provider
observes the socket close.

### Measured results (cancel point → outcome)

- **Current pump (production PG3 shape).** Worker returns at
  the cancel point in every phase (~2–10 ms), but the
  transport is abandoned, exactly as E1 found: preset cancel
  still sends (1 provider request); in silent/partial phases
  the provider socket stayed open until the client *process
  exited* (stub CLOSE at 4,307 ms vs cancel at ~1,204 ms);
  after [DONE] with a held-open connection the pump thread
  and fd linger (+1 thread, +1 fd, close only at exit);
  a completed slow stream likewise leaves the pump blocked
  in the next read (stub STILL-OPEN). Repeated ×8: **+8
  threads, +8 fds, +3.6 MB RSS, 8 provider sockets open
  simultaneously**, all closing only at process exit
  (t = 14,143 ms). Through a CONNECT proxy the abandoned
  tunnel likewise stayed open until process exit.
- **Direct blocking ureq (pre-PG3 shape).** No abandonment —
  the worker owns the response and drops it — but no
  responsiveness either: before-headers cancel noticed only
  when headers arrived (worker return 5,011 ms); silent and
  partial phases the worker never returned within the 6 s
  observation window (bound is the 600 s global timeout);
  the repeated-cancellation protocol could not complete
  (each cycle blocks). Source inspection agrees: ureq
  3.1.4's public API exposes no socket handle, no shutdown,
  no cancel token; phase timeouts are deadlines, not
  cancellation. **Transport-level cancellation is not
  available on the pinned ureq stack.**
- **Asynchronous transport (prototype: tokio current-thread
  runtime on the existing worker thread; reqwest 0.12,
  rustls, redirect policy none; the request future is raced
  against the cancel flag and dropped on cancel).** Genuine
  termination at every phase: preset cancel → **0 provider
  requests** (pre-dispatch check); before-headers → worker
  return at cancel +~10 ms, client fd/thread counts back to
  baseline at settle (the stub detected the closure at its
  first post-cancel write); silent streaming → worker
  return at cancel +~10 ms and **provider-observed socket
  close ~1 ms after the cancel point** (stub CLOSE 1,201 ms,
  cancel ≈1,200 ms); after partial output the same;
  [DONE] with held-open connection → the response drop at
  [DONE] closed the connection in the same millisecond the
  answer completed; slow stream completed fully (3 chunks,
  3.6 s); repeated ×8 → **8/8 sockets closed at their
  cancels, Δthreads 0, Δfds 0**, RSS +~2.1 MB one-off
  (runtime/stack resident, flat across repeats). Through a
  proxy the tunnel closed at the cancel point (proxy log:
  tunnel ended 1,281 ms, cancel ≈1,280 ms).
- **Isolated request execution (prototype: parent spawns
  the same binary as a request child running blocking ureq;
  cancel = kill + reap).** Genuine termination by
  construction (the kernel closes the child's sockets):
  spawn 1–2 ms, kill+reap under the 1 ms reporting
  granularity, provider-observed closure at the child's
  death in every phase, parent Δthreads/Δfds 0 across all
  scenarios including ×8; slow stream completed; preset
  cancel → 0 requests (parent checks before spawning).

### Preservation analysis (for the async candidate)

- **Proxy:** reqwest reads the same env variables by
  default (HTTP_PROXY/HTTPS_PROXY/ALL_PROXY/NO_PROXY) and
  honors NO_PROXY. One wire-visible difference, measured:
  for a plain-http target through a proxy, ureq opens a
  CONNECT tunnel while reqwest forwards in absolute form.
  For https targets both CONNECT. Plain-http providers are
  in practice local and NO_PROXY-bypassed; the difference
  is recorded, not hidden.
- **TLS:** rustls in both stacks (reqwest `rustls-tls`,
  webpki roots). The abort drops the TLS session with the
  socket. reqwest must be pinned `http1_only()`: its
  default ALPN would negotiate HTTP/2 with some providers,
  changing the wire protocol ureq never spoke.
- **Credential-origin protections:** redirect policy maps
  directly — `Policy::none()` for stored auth (production
  rule), limited (10) otherwise; the Authorization header
  is set explicitly per request by gev-ai in both worlds.
- **Request equivalence:** the body is the same
  `request_body_bytes` output; provider-visible header
  deltas are the transport's own (reqwest sends no default
  User-Agent where ureq sends `ureq/3.1.4` — pinnable
  explicitly if wanted).
- **Slow responses:** no timeouts are introduced; the
  stream is awaited indefinitely (the pre-existing 600 s
  global cap is a separate, pre-existing property — E1's
  wording note applies to any comment claiming otherwise).
- **Logging:** the worker still produces the request
  outcome in-process, so `request_end` claiming, payloads,
  and ordering are unchanged in shape. The process
  candidate instead has to ship outcome facts back over a
  pipe for the parent's logger — a new fidelity surface.
- **Costs:** async adds tokio + reqwest (+hyper) to
  gev-ai, the library every host links (~+2 MB resident in
  the prototype, longer builds); a current-thread runtime
  per request worker keeps the session architecture
  unchanged. The process candidate adds no dependencies
  and keeps the wire stack byte-identical (same ureq code
  in the child), at the cost of a per-request process
  protocol: spawn per request, the credential crossing to
  the child (stdin pipe only, never argv/env), child-crash
  mapping, self-spawn during updates (the locked-exe class
  on Windows), and a worker mode in every host binary
  (gev, gev-editor, the daemon).

### Bounded abandonment (fallback, weaker guarantees stated)

The pump plus every mitigation in E1's direction (b)
(pre-send check, bounded channel, [DONE]/error termination,
counting, a cap with admission backpressure, tracking,
abandonment logging) still does **not** terminate the
transport: the socket, thread, and provider operation live
until the provider acts or the 600 s global timeout fires,
and execution release under it can only mean "consumer
execution plus at most N tracked abandoned transports".
It does not meet R2's requirement of genuine local
transport termination before execution release and is
retained only as the documented fallback.

### Recommendation

Adopt the **asynchronous transport** for the request path
(reqwest + tokio current-thread runtime scoped to the
existing worker thread, `http1_only()`, redirect mapping
above, pre-dispatch cancel check): it is the only
in-process mechanism measured to terminate the transport
at every phase, it preserves the session/worker/logging
architecture and request equivalence, and its proxy delta
is confined to plain-http proxying. Isolated execution is
the credible alternative if the dependency cost is
rejected: termination is equally genuine, but the
request-worker process protocol is a larger architectural
change than the transport swap.

### Explicit execution-release event — design (for G7)

- A new daemon protocol event, `Released`, in the existing
  envelope (it therefore carries the connection's
  `session_id` and `turn_id`). Protocol version bumps
  3 → 4 (vocabulary change; stale combinations refuse
  cleanly under the established rule).
- Defined order on **every** path: turn events → `Finished`
  (consumer completion: the turn's terminal state has been
  delivered) → `Released` (execution release) → connection
  close (session closure, observed as EOF after `Released`
  — now distinguishable from daemon death, which shows no
  `Released`). Refusal paths emit Failed → Finished →
  Released (nothing was held; release is signalled so
  consumers have one invariant order).
- `Released` is written only after, in order: the request
  worker has terminated, the transport has terminated
  (with the recommended mechanism the worker's return
  implies the socket is closed), the session log is
  finalized (`session_end` written, via driver drop), and
  the execution permit is dropped. It is never inferred
  from admission; a black-box test observes it directly
  from the frame stream, including after cancellation,
  without consuming admission.
- The daemon module doc gains this lifecycle as protocol
  text (B2: named in a code comment is not documented in
  the protocol), replacing the `serve_client` comment as
  the normative statement.
- Embedded mode has no wire; the correspondence is
  documented (TurnEnded consumed = completion; drive's
  worker-wait return = release; logger drop = closure)
  and needs no change.

## G7 plan amendment (E2/R3, 2026-12-13)

Jo accepted Hana's E2 evaluation (recorded in evaluation.md),
authorized recording/pushing it, and decided: adopt
reqwest/rustls with current-thread Tokio for model request
execution only, accepting the projected dependency/binary
footprint increase; do not adopt the custom ureq connector;
retain process isolation as a fallback; amend the plan with all
E2 findings, then implement G7 with no additional investigation
approval cycle; local verification, remote CI, stop at
awaiting-evaluation; no PG4. Verbatim request: requests.md R3.
Index revision bumped to 3; G7 steps rewritten with the pins
below. The verified identity work and all existing G7 regression
requirements are retained.

### Correction to the G6 record (E2 B1)

The G6 statement above, "Transport-level cancellation is not
available on the pinned ureq stack", is overbroad and is
superseded by this correction (the G6 text stands as written).
What E2 verified: ureq 3.1.4's *supported* API has no cancel
token, socket handle, or shutdown. But its `unversioned`
connector chain (`Agent::with_parts`, `Connector`/`Transport`
traits, not semver-stable) allows a custom connector that
registers a `TcpStream` clone per connection and calls
`shutdown(Both)` on cancel (~120 lines replicating
`TcpTransport` semantics). Hana's measured evidence: preset
cancel 0 provider requests; before-headers, silent, partial,
[DONE]-held, TLS-stall and CONNECT-stall all terminate at the
cancel point with provider-observed closure; slow stream
completes; 8x repeated silent cancels return threads/fds to
baseline with RSS plateaued; no new dependencies. Its limits:
connection establishment does not terminate — SYN-pending
connect has no socket handle until `connect_timeout` returns
(worker not returned 4 s after cancel, bounded only by the
10 s connect timeout, outside the 2 s release bound), and DNS
resolution has the same shape; it also costs owning a
TcpTransport replica, a per-connection socket registry, and
breakage risk on ureq minor bumps. Jo rejected it for exactly
the establishment limitation and the unversioned interface.
Reqwest terminated the SYN-pending phase at cancel (501 ms vs
cancel 500 ms) through a supported API. Process isolation
(spawn 0-3 ms, kill+reap 0.5-2.7 ms, closure in every phase)
remains the retained fallback, not the chosen mechanism.
Ether's G6 prototype source/results were absent from the
evaluator's machine and are not in this repo; G6's transcribed
numbers were independently reproduced by E2 and the record
should cite E2's evidence, not unreachable artifacts.

### E2 B2 pins adopted into G7

- Client lifecycle/pooling: reqwest `Client` constructed per
  model request on the worker, `pool_max_idle_per_host(0)`; no
  idle socket or pooled [DONE] connection outlives a request,
  so baseline resource pins do not depend on pooling.
- Timeouts: existing connect 10 s and total 600 s preserved
  (`connect_timeout` + `timeout`); no receive/inactivity
  timeout is added, so legitimate slow streams complete; the
  600 s total cap remains a pre-existing bound on a single
  request and comments must say so.
- Versions/features: reqwest `=0.12.28`,
  `default-features = false`, features
  `rustls-tls-webpki-roots`, `stream`, `gzip`, `system-proxy`
  (gzip and system-proxy are behaviour-bearing: without them
  accept-encoding/decompression and env-proxy reading silently
  change); no `socks` (parity with ureq as built), no
  native-tls, no http2 — `http1_only()` pins HTTP/1.1 and no
  ALPN HTTP/2 negotiation. Tokio `=1.54.1`, features `rt`, `net`,
  `time`, `macros` (the IO driver and `select!`); current-thread runtime scoped to the existing worker
  thread per request.
- Cancel-outcome facts: the cancel race lives inside the
  send/stream loop over shared partial state, never as a
  whole-future select that discards accumulated facts; cancel
  after headers records the real status, TTFT, partial
  content/reasoning and usage when received. The
  `Session::cancel` log claim reads worker-published
  status/usage facts instead of claiming `status: None`.
- Error semantics: reqwest errors are mapped through their
  source chain to specific user-facing text (connection
  refused, TLS, DNS causes named), never embedding the request
  URL or credential; non-2xx/provider-error text unchanged.
- Line/error-body bounds: SSE line accumulation and the
  non-2xx body remain unbounded, explicitly accepted as the
  pre-existing shape; incremental `chunk()` consumption
  restores TCP backpressure that the unbounded pump channel
  removed. No new cap is introduced in G7.
- Transport scope: model request execution only. Discovery
  (`list_models`/`test_connection`, 60 s global) and gev-cli
  update stay on ureq unchanged, so the footprint is additive
  in both host binaries, as E2 projected.
- Cancel wakeup: bounded poll race (<=25 ms) on the existing
  `Arc<AtomicBool>` inside the async loop; host signatures
  (`spawn_request_traced`, `Session::cancel`/`reset`) and the
  three hosts are unchanged in shape.
- Preservation deltas recorded, not hidden: plain-http
  through a proxy is absolute-form under reqwest vs CONNECT
  under ureq (https CONNECTs in both; NO_PROXY bypass in
  both); redirect handling pins Authorization withheld on
  every redirect (stored auth: no redirects at all; other
  auth: limited 10) and disables the added Referer, matching
  ureq's `RedirectAuthHeaders::Never` behaviour rather than
  reqwest's same-host forwarding default; the existing
  User-Agent value is sent explicitly.

### E2 B3 pins adopted into G7

- Scoped invariant: Finished -> Released -> EOF holds for
  every admitted connection that submits a request frame.
  Busy admission is pre-admission (no session, turn, or
  permit for that connection) and carries only the Busy
  admission frame. Pre-request disconnect/timeout (no request
  frame read) carries no envelope; the permit is released by
  drop and the connection ends.
- Finished timing: attempted before `wait_for_worker` on
  normal, interrupted, timed-out and refusal paths alike, so
  consumer completion always precedes release on the wire.
- Released preconditions, in order: worker terminated (which
  under the async transport implies the local socket is
  closed), driver dropped (session log finalized,
  `session_end` last and exactly once), permit dropped. Only
  then is Released attempted, and only if Finished was
  delivered, so Released never precedes Finished.
- Cleanup independence: worker wait, log finalization and
  permit release are unconditional and never depend on
  Finished or Released delivery. Released delivery is
  best-effort; its failure (disconnect/write error) does not
  fail the session or delay cleanup. Disconnect makes
  Finished/Released unobservable to that consumer; the
  EOF-after-Released vs daemon-death distinction holds for a
  connected consumer, and the protocol text says so. EOF may
  lag Released by the control watcher's <=100 ms poll.
- Client consumption (v4): Finished decides the outcome; the
  client then waits bounded (5 s) for Released/EOF, returns
  the decided outcome on Released, EOF, or timeout (release
  unobserved is not outcome failure and must not hang for the
  turn timeout), and treats EOF before Finished or Released
  before Finished as protocol failure. Stale v3/v4
  combinations refuse cleanly at admission and at the request
  version pre-check, zero provider requests.
- Racy test fix: in-band-cancel raw-socket test asserting
  Cancelled, Finished, Released, EOF in order, `session_end`
  already logged when Released is observed, and immediate
  follow-up admission; killed-client variant polls admission
  against a bound-based deadline. No sub-bound latency
  asserts; the single-shot admission assert that failed 7/40
  locally (admission Ready median 20.8 ms/max 89.5 ms after
  `turn_end` — the test raced the flush, release was not
  stuck) is removed.
- Footprint: actual production stripped sizes per host binary
  and dependency counts (gev-ai closure, lock total) are
  measured after implementation against the pre-G7 baseline
  and E2's projection (+1.3-1.6 MB/host, gev-ai closure
  130->183) and recorded in the close-out.
- 2026-12-13 [closure]: Accepted by Jojo after E3 accept (`4cd9abe`). Task closed and archived with E1/E2/E3 and the G6 investigation record preserved. Remaining limitations and deferred work (DNS-phase cancellation, connection-establishment coverage, protocol edge-path pins, archive-limit separation, 307/308 cross-origin body forwarding, plus fixture-only items) are recorded in the index closure section. PG4 proceeds as a separate task; no PG5, no gevh.
