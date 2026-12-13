---
id: pg3-session-lifecycle
status: done
base: ad768dc
revision: 3
requests: [R1, R2, R3]
evaluation: accept
related: [shared-harness-runtime, pg1-harness-consolidation, pg2-daemon-authority]
---

# PG3: Session lifecycle and identity

Make the harness's session lifecycle one coherent, observable
model, per the accepted shared-harness-runtime assessment (§5.3,
§7 PG3) and R1: one session identity across runtime events and
logs with a distinct turn identity; consumer completion, execution
release, and session closure explicitly observable and distinct;
responsive cancellation with a short, documented, experimentally
verified execution-release bound; and correct logging termination
(session_end last, exactly once) in every host.

Done when:
- The executing session's identity is the same value in the
  daemon's runtime events and in the session log (and the editor
  follows the same rule: its log carries its session's identity);
  a turn identity distinct from the session identity is carried
  across the turn's runtime events and log records.
- Consumer completion, execution release, and session closure are
  separately observable points in the daemon lifecycle (and named
  as such), not inferred from transport EOF.
- Cancellation releases execution within a short bound that is
  documented and experimentally verified against a controlled
  fixture, including against a provider that goes silent
  mid-stream; no receive timeout is introduced that can terminate
  a legitimate slow response (a slow-stream fixture completes).
- Every host's session log ends with session_end, last and
  exactly once (CLI embedded, daemon, editor).
- The close-out references, for each criterion, its
  implementation location and verification evidence, checked
  against the actual code.
- PG1/PG2 contracts and embedded behavior are preserved (fixture
  harness equivalence; protocol version unchanged unless a wire
  change forces a bump, which the criteria above do not require:
  the daemon event envelope already carries session identity, and
  turn identity rides the existing envelope).

Out of scope: persistent conversations, detached execution,
gevh integration, editor driver migration, PG4+ work.

## Plan

- [x] G1: Investigation record — transport cancellation behavior and identity wiring | evidence: notes.md (ureq 3.1.4 sources; ai/src/client.rs request path)
  - [x] S1: Establish from the pinned ureq 3.1.4 source and the gev-ai request path how cancellation propagates today, what blocks, and which mechanisms can bound execution release without a response-killing receive timeout; record the selected mechanism and rejected alternatives in notes.md.
  - [x] S2: Map every session-id minting point and consumer (logger creation, daemon event envelope, editor attach) and the current turn numbering, as the identity group's starting facts.
- [x] G2: Unified session identity and turn identity | tests: gev-ai 297 lib + integration green, daemon identity integration test, editor identity test (local)
  - [x] S1: gev-ai Session owns its identity (minted at construction; the daemon host supplies the connection's id so pre-driver events and the session share one value); expose id and current turn identity.
  - [x] S2: Logger creation takes the session's identity (shared bootstrap and editor attach), so the log directory, session_start, and every event carry the session's id; daemon events take the executing session's id and the turn identity.
  - [x] S3: Pin identity unification with tests (daemon event session_id == log session_id; turn identity distinct and consistent across a turn's events and log records; editor attach follows the same rule).
- [x] G3: Lifecycle observability and logging termination | tests: identity test closure assertions, editor termination test, PG1 CLI evidence carried (local)
  - [x] S1: Name and pin the daemon lifecycle points — consumer completion (Finished written after the turn's terminal state is delivered), execution release (permit released after the request worker has left), session closure (connection served to its end) — with tests observing each distinctly, including after cancellation.
  - [x] S2: Audit logging termination in all three hosts; the editor gains an explicit, exactly-once session_end at session close; tests assert session_end is last and exactly once per log.
- [x] G4: Responsive cancellation with a verified release bound | tests: worker bound 30 ms and daemon release 52 ms measured locally against silent-provider fixtures; slow-stream completion (local)
  - [x] S1: Implement the mechanism selected in G1 so a cancelled request's worker returns promptly even when the provider is silent mid-stream, without any new receive timeout on the response body.
  - [x] S2: Measure the cancel-to-execution-release bound against controlled fixtures (silent provider; slow-but-legitimate stream completes) and document the bound and its mechanism in code and the task record.
- [x] G5: Verification and close-out | tests: gev-ai 320 pass, gev-cli 150 pass + 2 ignored (bin) and all integration targets green (cli_pipes 30), gev-editor 602 pass (lib), fixture harness equivalent in all modes (local)
  - [x] S1: Full local verification (per-suite TMPDIR discipline), fixture harness equivalence in all modes, per-criterion evidence table in the close-out checked against the code.
  - [x] S2: Close out at awaiting-evaluation, push, submit CI without waiting.
- [x] G6 (E1/R2): Cancellation architecture investigation and corrective plan — no production changes | evidence: prototypes and results in ~/workspace/pg3-cancel-proto/ (drive.py, results.json); findings in notes.md
  - [x] S1: Correct the G5 close-out record (test counts per platform and target, harness baseline revision/sample count and comparison scope) and account for the outstanding lock-message discrepancy, as dated corrections.
  - [x] S2: Prototype and measure the candidate mechanisms — transport-level cancellation on the pinned ureq stack, an asynchronous transport with explicit cancellation, isolated request execution, bounded abandonment as fallback — across the five cancellation phases, measuring socket closure, worker termination, threads, descriptors, memory, latency, and repeated-cancellation behavior.
  - [x] S3: Design the explicit execution-release protocol event (session + turn identity; completion / release / closure distinct and ordered; no admission inference).
  - [x] S4: Present the investigation, measured evidence, recommended mechanism, and the corrective plan (G7, unimplemented) for Jojo's review; stop.
- [x] G7 (E1,E2,R3): Corrective implementation — reqwest/rustls async transport for model execution, Released protocol v4, racy-test fix; stop at awaiting-evaluation, no PG4 | tests: gev-ai 326 pass, gev-cli 150 pass + 2 ignored (bin) and 91 integration pass (cli_pipes 32), gev-editor 627 pass (602 lib + 25 integration), racy-test replacement 20/20 repeat (local); CI submitted, see close-out
  - [x] S1: Record Jo's R3 decision and correct the G6 record per E2 B1 (custom-connector evidence, rejection rationale, process isolation retained as fallback); amend this plan with every E2 B2/B3 pin before implementation.
  - [x] S2: Replace model-request execution transport only (discovery and update stay on ureq unchanged): reqwest =0.12.28 (default-features=false; rustls-tls-webpki-roots, stream, gzip, system-proxy; no socks, no native-tls, no http2) + tokio =1.54.1 (rt, net, time, macros) current-thread runtime on the existing worker thread; http1_only; client constructed per request with pool_max_idle_per_host(0) so no idle socket outlives a request; connect timeout 10 s and total timeout 600 s preserved; no receive/inactivity timeout (slow streams complete); pre-dispatch and pre-send cancel checks; cancel raced inside the send/stream loop so status, TTFT, partial content/reasoning and usage facts survive cancellation, including the Session::cancel log claim; response and client dropped on cancel, [DONE], error and completion so worker return implies local transport termination in every phase (preset, connect establishment, before headers, silent, partial, [DONE]-held); remove the detached pump.
  - [x] S3: Preserve contracts: same request body bytes and headers (including the existing User-Agent value); stored-auth redirects not followed, other auth limited to 10 with Authorization withheld on every redirect and no added Referer; proxy env handling via system-proxy with NO_PROXY bypass, plain-http absolute-form delta recorded; rustls with webpki roots; transport errors mapped through the source chain to specific user-facing text without the request URL or credential; non-2xx and provider-error handling unchanged; SSE line and error-body accumulation remain unbounded as before (explicitly accepted pre-existing shape, backpressure restored by incremental chunk consumption); cancel wakeup is a bounded poll race (<=25 ms) on the existing AtomicBool, host signatures unchanged.
  - [x] S4: Released protocol v4: VERSION 4 with Released in the session/turn envelope; for every admitted connection that submits a request frame, order is terminal events, then Finished, then Released, then EOF; Finished is attempted before wait_for_worker on normal, interrupted, timed-out and refusal paths alike; Released is attempted only after worker termination (transport closed), driver drop (session log finalized) and permit drop, and only when Finished was delivered; runtime cleanup (worker wait, log finalization, permit release) is unconditional and never depends on Released delivery, whose failure is best-effort and does not fail the session; Busy admission and pre-request disconnect/timeout carry no envelope (no session turn was admitted) and release the permit by drop; disconnect/write-error after Finished makes Released unobservable to that consumer, which the protocol text states; EOF may lag Released by the watcher's <=100 ms poll.
  - [x] S5: Protocol text and client consumption: daemon module doc states the lifecycle, ordering, scoped invariant and edge paths normatively; the v4 client consumes Finished as consumer completion, then waits bounded (5 s) for Released/EOF before returning the already-decided outcome, treats EOF/timeout without Released after Finished as release-unobserved rather than hanging or discarding the outcome, and treats EOF before Finished or Released before Finished as protocol failure; stale v3/v4 combinations refuse cleanly both ways with zero provider requests.
  - [x] S6: Regression pins: repeated-cancellation accumulation returns threads/fds/sockets to baseline; preset cancel sends zero provider requests; cancel before headers and during silent/partial streaming terminates the transport provider-side; [DONE]-held-open closes; slow-stream completion; proxy fixtures; cancel-after-headers log claim carries real status and partial facts; in-band-cancel raw-socket order test (Cancelled, Finished, Released, EOF, session_end already logged at Released, immediate follow-up admission); killed-client admission polling against a bound-based deadline with no sub-bound latency asserts, replacing the racy single-shot assert in daemon_refuses_concurrent_asks_and_cancels_on_client_exit.
  - [x] S7: Align the second-daemon lock message to name the AI daemon instead of the generic file-update text, on the Unix bind path, with the Windows first-instance failure mapped to the same message.
  - [x] S8: Correct the G4 comment overclaims (600 s total cap stated accurately; release bound restated against transport termination); measure actual production stripped binary sizes per host and dependency counts (gev-ai closure, lock total) against the pre-G7 baseline and E2's projection and record them; full local verification per-suite TMPDIR discipline, fixture harness, push, submit remote CI, close out at awaiting-evaluation.
## Notes

- G1 investigation (2026-12-12, detail in notes.md): the pinned
  ureq 3.1.4 exposes no cancellation handle for an in-flight call;
  gev-ai's worker checks the cancel flag between SSE line reads,
  but a silent provider leaves it blocked in a read bounded only
  by the 600 s global timeout — today's cancel-to-release bound
  in daemon mode. Selected mechanism: a detached line-pump thread
  inside the request worker, so the worker waits on line arrival
  or cancellation with a short poll and returns promptly on
  cancel; the pump thread is bounded by the existing global
  timeout and holds no session state. No receive timeout is added.
- PG2 closed and archived before this task opened (E3 accept;
  `tasks/archive/2026-12-12-pg2-daemon-authority/`).
- Close-out — per-criterion evidence (checked against the code
  at submission):
  - **Unified session identity.** Implementation: `Session`
    owns `id` (ai/src/session.rs: minted in `Session::new`,
    adopted via `Session::with_id`); `AiLogger::create_with_id`
    and the shared `bootstrap_logger(base, session_id, …)`
    (ai/src/ailog.rs), called with `session.id()` by the CLI
    (`attach_cli_logger`) and the editor (`ai_log_ensure`);
    the daemon mints the connection id in `serve_client`,
    `Driver::new_with_id` adopts it, and `EventSequence`
    stamps it on every event (cli/src/daemon.rs). Evidence:
    `daemon_events_and_log_share_one_session_identity`
    (cli/tests/cli_pipes.rs) — every frame's session_id equals
    the log directory's suffix and every log record's
    session_id; the editor test
    `ai_logging_carries_the_session_identity_and_ends_once`
    (tui/src/app/tests.rs) — same rule for the panel session.
  - **Distinct turn identity.** Implementation: the session's
    unconditional `turn_seq` (incremented at every committed
    send, logged or not), `Session::turn_id()` =
    `<session>/<n>`; daemon events carry `turn_id`
    (`SessionEvent.turn_id`); log turn records carry the same
    number (`turn_id` field in ailog turn records, payload
    names t<n>-… unchanged). The daemon protocol version
    bumped 2 → 3 for the envelope addition, per the G3 rule
    that a schema change bumps the version; stale
    combinations still refuse cleanly (the version-1 tests
    updated to expect admission version 3). Evidence: the
    identity test asserts every frame's turn_id is
    `<session>/1`, distinct from the session id, and the
    log's turn_start numbers turn 1;
    `daemon_event_ids_are_unique_across_sessions_and_ordered_within_each`
    pins turn identity at the unit level.
  - **Consumer completion / execution release / session
    closure, distinctly observable.** Implementation: the
    three points are named in `serve_client`
    (cli/src/daemon.rs) — completion is the Finished frame
    (on the interrupted path it is written before release,
    deliberately, so the consumer learns the outcome
    promptly); release is `wait_for_worker` + driver drop
    + permit drop; closure is `serve_client` returning
    (stream drop). Evidence: the identity test observes
    completion (Finished frame) and closure (EOF read
    after Finished) separately; release is observed by
    the admission probe in
    `daemon_releases_execution_promptly_after_client_disconnect_mid_silence`
    (Busy → Ready) and by the follow-up ask served in
    `daemon_refuses_concurrent_asks_and_cancels_on_client_exit`.
  - **Responsive cancellation, documented bound.**
    Implementation: `pump_request` / `PumpEvent` /
    `PUMP_POLL` (ai/src/client.rs) — a detached pump
    thread owns the blocking send and line reads; the
    worker polls at 25 ms and returns the cancelled
    outcome promptly; no receive timeout added (the
    slow-stream path waits indefinitely, as before).
    Documented bound: **2 seconds** from cancellation
    taking effect to execution release (stated at
    `PUMP_POLL`). Measured locally: cancel-to-worker-
    return **30 ms** (`cancel_releases_the_worker_while_the_provider_is_silent`,
    ai/tests/ai_client.rs, asserted < 2 s);
    client-disconnect-to-daemon-release **52 ms**
    (cli_pipes release test, asserted < 5 s for CI
    headroom). No-timeout evidence:
    `daemon_slow_stream_completes` — chunks 1.2 s apart
    complete normally through the daemon.
  - **Logging termination.** Implementation: `AiLogger`
    session_end is exactly-once guarded and written on
    drop (ai/src/ailog.rs); hosts end the session by
    ending the logger's ownership (CLI run end, daemon
    driver drop, editor model drop). Evidence: the
    daemon identity test and the editor identity test
    both assert session_end is the last record and
    occurs exactly once (and that none appears while
    the editor session is open); the CLI embedded case
    is PG1-proven and re-verified by the fixture
    harness's identical log event sequences.
  - **PG1/PG2 preservation.** Fixture harness: provider
    fingerprints and log event sequences byte-identical
    to the pre-PG2 binary in embedded, cold-daemon, and
    warm-daemon modes. Embedded behavior otherwise
    unchanged except the two intended deltas: its logs
    now carry the session's own id by construction
    (same value the logger minted before — the CLI
    session is the logger's only consumer), and its
    cancellation is prompt under provider silence
    (the pump), where it previously waited for the
    next chunk.
  - **Contract change recorded:** the pre-PG3
    concurrency test expected the execution slot to
    stay busy until the *provider* finished its
    response after a cancellation. PG3's release
    criterion supersedes that expectation: release
    follows the worker, which now returns within the
    bound regardless of the provider. The test
    (`daemon_refuses_concurrent_asks_and_cancels_on_client_exit`)
    was updated to assert admission-without-completion
    before the provider resumes, and completion after;
    its log assertions (turn_end cancelled, session_end
    last, request_end cancelled) are unchanged.
  - Commits are grouped by area (identity in gev-ai +
    hosts; lifecycle/cancellation in the daemon, the
    request path, and the test suites) because the
    groups share files; each commit names its groups.

- Corrections to the G5 close-out (2026-12-13, per E1 and R2;
  the G5 text above stands as written and is corrected here):
  - **Test counts.** The editor figure is a lib-only count:
    gev-editor totals **627** (602 lib + 25 integration); PG3
    added one lib test over PG2's 626. gev-ai **320** is the
    Ubuntu total (297 lib + 23 integration; macOS 318,
    Windows 317 by cfg). gev-cli bin is 150 pass + 2 ignored
    on Linux (Windows 149 + 2); `cli_pipes` is 30 on Unix,
    25 on Windows. CI run 48995006629 was 12/12 at `fd946d8`.
  - **Harness baseline.** The equivalence comparison ran
    against the PG1-era outputs (`pg1-before-*.json`,
    recorded before PG2, samples 2), not an unnamed
    "pre-PG2 binary" in the abstract; the comparison covers
    provider request-body hashes and sorted log event-kind
    sequences only — not stdout/stderr beyond the harness's
    own assertions, identities, payloads, refusals, or
    cancellation. The evaluator's independent re-run
    (pre-PG3 `ff05590` vs `fd946d8`, samples 1) found the
    same equivalence within that scope.
  - **Lock-message discrepancy — accounted.** The accepted
    assessment's §9 PG3 done-when included aligning the
    daemon refusal/lock messages noted in the
    shared-harness-runtime G1 evaluation. The `asking …`
    ordering half was fixed in PG2. The other half — the
    second-daemon lock error surfacing
    `acquire_open_lock_guard`'s "another gev process is
    updating this file" text — was omitted from this task's
    plan and done-when (an implementer scoping miss), left
    untouched by PG3, and not disclosed in the close-out.
    It is carried explicitly into the corrective plan
    (G7) below.
  - Also noted from E1: the close-out was committed before
    the final CLI identity fix (`fd946d8`) it describes;
    the evaluated tree is correct, the record order was
    not. And two wording overclaims in G4 code comments
    ("waited on indefinitely" — the 600 s global timeout
    still terminates longer generations) are listed for
    correction in G7.

- G7 close-out (2026-12-13, per E1/E2/R3; implementation
  `c88039d` + `2852371` on top of plan r3 `e4da292`):
  - **Transport (B1/B2).** Model request execution only now
    runs reqwest =0.12.28 (default-features=false;
    rustls-tls-webpki-roots, stream, gzip, system-proxy;
    no socks/native-tls/http2) on a current-thread tokio
    =1.54.1 (rt, net, time, macros) runtime on the existing
    worker thread; http1_only; client per request,
    pool_max_idle_per_host(0); connect 10 s, total 600 s
    across redirect hops, no receive/inactivity timeout.
    Discovery and update stay on ureq unchanged. The
    detached pump is removed; preset cancel sends zero
    provider requests; every send/stream/error-body await
    is cancel-raced over shared partial state, so worker
    return implies local transport termination and the
    Session::cancel claim carries real status/usage.
    Redirects: stored-auth never followed; other auth
    max 10, Authorization withheld on every hop, no
    Referer added, 301/302/303 bodyless GET, 307/308
    resend body without the credential (ureq declined
    these; recorded deviation). Non-stored redirect
    following now completes where ureq's retained
    Content-Length with a dropped body hung (recorded
    deviation; the characterization test was rewritten).
    Plain-http proxy requests use absolute-form
    (recorded delta, fixture-pinned). Errors map through
    the source chain without URL or credential. SSE
    line/error-body accumulation remains unbounded
    (accepted pre-existing shape); incremental chunk
    consumption restores backpressure.
  - **Released protocol v4 (B3).** VERSION 4; admitted
    request connections observe terminal events, then
    Finished, then Released, then EOF. Finished is
    attempted before wait_for_worker on normal,
    interrupted, timed-out and refusal paths; Released
    only after worker termination, driver drop (log
    finalized) and permit drop, and only if Finished was
    delivered; cleanup is unconditional and never depends
    on Released delivery. Busy and pre-request
    disconnect/timeout carry no envelope. The v4 client
    decides the outcome at Finished, waits bounded 5 s
    for Released/EOF, treats EOF/timeout without Released
    after Finished as release-unobserved, and EOF before
    Finished or Released before Finished as protocol
    failure. Stale v3/v4 refuse cleanly both ways with
    zero provider requests. The daemon module doc states
    the lifecycle normatively. Second-daemon lock refusal
    now names the AI daemon on Unix and Windows.
  - **Racy test.** `daemon_refuses_concurrent_asks_and_
    cancels_on_client_exit` rewritten lifecycle-aware
    (session_end finalization wait + admission polling
    against a bound deadline, no sub-bound asserts);
    20/20 repeat passes locally (pre-fix reproduction was
    7/40). New in-band-cancel raw-socket test pins
    Cancelled -> Finished -> Released -> EOF with
    session_end already logged at Released and immediate
    follow-up admission against a stalled provider.
  - **Verified locally (Linux, per-suite TMPDIR).**
    gev-ai 326 pass (297 lib + 29 integration incl.
    ai_client 12: preset zero-request, before-headers
    and silent/partial provider-side closure, [DONE]-held
    closure, repeat-8 resources to baseline in a child
    process, redirect/error pins). gev-cli 150 pass +
    2 ignored (bin) and 91 integration pass (cli_pipes
    32, daemon subset 15). gev-editor 627 pass (602 lib
    + 25 integration). The external fixture harness is
    not in this repo and was not re-run; in-repo
    equivalence tests (identical snapshot requests/logs,
    context policy) pass within cli_pipes.
  - **Measured footprint (release, stripped, Linux).**
    gev 8,300,008 -> 9,944,072 B (+1,644,064 B, 1.57 MiB,
    +19.8%); gev-editor 50,186,632 -> 51,826,088 B
    (+1,639,456 B, 1.56 MiB, +3.3%) against the cba648f
    baseline built the same way. E2 projected
    +1.3-1.6 MB/host. Dependency closure (Linux, normal
    edges, excluding the host crate): gev-ai 129 -> 185,
    gev-cli 147 -> 201, gev-editor 239 -> 292; lock
    totals: ai 212 -> 262, cli 235 -> 284, tui 396 ->
    441. E2 projected gev-ai closure 130 -> 183
    (including itself) and ai lock 212 -> 260.
  - **Deviation beyond plan.** The per-executable update
    staging cap rose 128 -> 256 MiB: the async
    transport's debug/test images exceed 128 MiB and the
    update tests seal/stage them as fixtures (7 failures
    before the change); release images remain far below
    either bound and the archive stays bounded by
    MAX_EXPANDED/MAX_ARCHIVE_BYTES.
  - **CI.** Implementation head 2852371 run 49066377132:
    11/12; the Windows test job failed only on this
    task's new transport-error test asserting the Unix
    wording "connection refused" against Windows' "actively
    refused it (os error 10061)" — the error mapping named
    the cause correctly. Assertion relaxed to "refused"
    in `d5f20c4`; its run 49067829900 completed success,
    12/12, at that exact head (observed 2026-12-13).
  - Stop at awaiting-evaluation for independent E3. No
    PG4, no merge, nothing published.

## Not verified

- Windows/macOS behavior of the async transport, Released
  ordering and lock-message mapping: local verification is
  Linux-only; remote CI is the platform leg.
- DNS-resolution-phase cancellation (egress interception
  in the build VM; the resolver thread may linger after
  the worker returns), real provider endpoints and
  public-root TLS, SOCKS and proxy auth, 307/308 against
  a real provider, NO_PROXY matching nuances beyond the
  fixtures.
- The external fixture harness was not re-run for G7 (not
  in this repo); equivalence evidence is the in-repo
  daemon equivalence tests only.
- The editor's production exit path remains verified
  through the model-drop test seam, not by driving the
  real binary to quit.

## Closure (2026-12-13)

Accepted by Jojo on 2026-12-13, following the independent
E3 evaluation verdict of **accept** (evaluation.md;
implementation `d5f20c4`, documentation head `5c1e4b5`,
evaluation commit `4cd9abe`; CI 12/12 at the exact
implementation head). This folder is archived with all
evaluation rounds (E1, E2, E3) and the G6 investigation
record preserved; the G6 prototypes and raw results remain
outside the repo in `~/workspace/pg3-cancel-proto/`
(drive.py, results.json). Two items in "Not verified"
above are corrected by E3: the external fixture harness
**was** re-run by the evaluator (script in-repo at
`scripts/measure-cli-daemon.py`; PG1-era baselines
external) and found provider fingerprints and log
event-kind sequences identical in embedded, cold-daemon
and warm-daemon modes; and 307/308 forwarding was
verified black-box against a controlled two-origin stub
(byte-identical body resent, no Authorization, no
Referer) — "against a real provider" remains unverified.

### Remaining limitations and deferred work (recorded at closure)

Carried forward explicitly; none blocks PG4, and each is
owned by a future group or by Jojo's scheduling decision:

- **DNS-phase cancellation.** Cancellation during DNS
  resolution does not guarantee transport termination: the
  resolver thread may linger after the worker returns, so
  "worker return ⇒ local transport terminated" does not
  cover the DNS phase. Deferred: any resolver-abort or
  bounded-resolution work is a future transport group.
- **Connection-establishment coverage.** Cancellation
  during TCP connect has no in-repo test pin; it is
  covered structurally (the connect is inside the raced
  future) and by the E2 prototype measurements only.
  Deferred: a SYN-pending fixture pin.
- **Protocol edge-path coverage.** Code-verified but
  unpinned branches: Released ordering on the TimedOut
  path specifically, Released write-failure best-effort
  behavior, and the client's release-unobserved branch.
  A non-JSON (garbage-bytes) request frame receives no
  refusal envelope (bare EOF, which the v4 client treats
  as protocol failure) — the refusal-order wording covers
  parseable frames only in practice. Deferred: pins for
  these branches.
- **Archive-limit separation.** The per-executable staging
  cap raise (128 → 256 MiB, justified by ~140 MiB debug
  images; release images ≤ ~50 MiB) widened one shared
  constant (`MAX_EXECUTABLE`) that also bounds
  downloaded-archive members. Aggregate bounds
  (MAX_ARCHIVE_BYTES, MAX_EXPANDED) are unchanged.
  Deferred: split the archive-member cap from the
  seal/stage cap, or record a deliberate decision to keep
  one constant.
- **307/308 cross-origin request-body forwarding.** For
  non-stored auth, 307/308 redirects resend the request
  body (prompt content, including file content a turn
  carries) to the redirect target origin, without the
  credential; stored-auth never follows redirects. This
  is a disclosed deviation from ureq, which declined
  these redirects. Deferred: a 307/308 regression pin
  (body resent, credential withheld), and a deliberate
  decision on whether body forwarding should be
  restricted to same-origin.
- Also carried: real-provider endpoints, public-root TLS,
  SOCKS and proxy-auth remain fixture-only; Windows/macOS
  async-transport behavior rests on CI at the exact
  revision; the editor exit path is verified through the
  model-drop test seam, not the real binary; the stale
  `ai/src/lib.rs` surface description (mentions ureq
  only) awaits a doc touch.
