# E1 — 2026-12-12

**Verdict** `accept`

Evaluated implementation `4dc9661` on `cli-daemon-g1` (base `a629e28`,
handoff `0a6308c`), inspected independently before reading the close-out.
No blocking findings. The full test matrix and benchmark suite were not
repeated; the checks below are targeted black-box probes against a local
counting provider stub (Linux, debug build of the exact revision), plus
code inspection of the daemon, session driver, and native transports.

## Verified findings

### Configuration freshness and proxy environment

- The daemon re-resolves the provider from the config root on every
  request and refuses before dispatch when the resolved configuration
  differs from the client's fingerprint. The fingerprint covers every
  `AiConfig` field except `selection_block`, which is checked separately;
  authenticated providers are refused on both sides of the boundary.
  Editing the model after daemon startup is picked up by the resident
  daemon, so it does not serve stale configuration.
- The proxy fingerprint covers exactly the variables the pinned ureq
  3.1.4 consults (`ALL_PROXY`/`all_proxy`, `HTTPS_PROXY`/`https_proxy`,
  `HTTP_PROXY`/`http_proxy`, `NO_PROXY`/`no_proxy`). Non-UTF-8 values,
  which ureq would ignore, still refuse — the safe direction.
- Reproduced with zero provider requests in every refusal case: raw IPC
  requests with a wrong config fingerprint and with a wrong proxy
  fingerprint (with a correct-fingerprint control executing), and
  end-to-end asks with a daemon-only proxy, a client-only proxy, and a
  `NO_PROXY`-only difference. Identical proxy environments execute, and
  the slot is free after refusals. A residual race remains between the
  daemon's resolve and dispatch, the same class as the embedded
  pre-dispatch freshness gate.

### Abrupt client disconnection

- Before submission: 20 connect-and-close cycles (half before reading
  the admission frame), a partial-frame disconnect, and a silent holder
  that occupied the slot (second ask refused as busy) then disconnected
  all left the daemon alive; the next ask succeeded in each case, with
  slot recovery ~0.02 s after the holder disconnected. A holder that
  never submits is bounded by the 5 s read timeout.
- During execution: killing the client mid-request left the daemon
  alive. The execution slot stayed busy while the provider worker was
  blocked on a held-open stream, and recovered ~0.01 s after the worker
  left; the subsequent ask succeeded. A second daemon for the same
  config root is refused by the lock and the first keeps serving; a
  stale socket after `kill -9` is reclaimed on restart.
- Availability bound, by design: slot recovery waits for the cancelled
  HTTP worker. Against a provider that holds the stream open silently,
  that wait is bounded only by ureq's 600 s global timeout from request
  start, even though the driver reports timeout/cancellation to a
  connected client much earlier. Subsequent asks are refused as busy
  for that whole window. This is the correct trade against concurrent
  execution and late log writes for G1, but the bound should be
  documented, and a receive timeout considered, before anything relies
  on prompt slot recovery.

### Cancellation and log finalization during NEED

- With `--log`, a NEED round followed by a held-open follow-up stream:
  killing the client after the follow-up dispatched produced exactly
  `session_start, turn_start, request_start, request_end, retrieval,
  request_start, request_end, turn_end, session_end`, with request
  outcomes `(1, completed)`, `(2, cancelled)`, one `turn_end`
  (`cancelled`), and `session_end` last and exactly once. The next
  logged ask succeeded in a separate, complete session log.
- Mid-cancel, `request_end` and `turn_end` were already written while
  the provider stream was still held; `session_end` landed only after
  the worker left and the driver dropped, before the slot was released.
  The same ordering held for the v1 cancel byte: `Cancelled` and
  `Finished` reached the client promptly, the slot stayed busy until
  the worker left, and the log then finalized with `session_end` last.
  So `Finished` does not mean the log is complete; admission of the
  next ask is the barrier that guarantees finalization. Worth stating
  where the protocol is documented.
- Minor: a daemon refusal (config/proxy) is preceded by the client's
  `asking …` line even though nothing was sent, unlike the embedded
  freshness refusal. Cosmetic only. The second-daemon lock error also
  reuses a misleading "another gev process is updating this file"
  message.

### Benchmark methodology

- The recorded numbers support the recorded decision: the ready daemon
  shows no clear latency win over embedded (bare median to provider
  19.02 ms vs 18.55 ms; large file slower through the daemon) at roughly
  double the sampled working set plus ~7–9 MiB resident idle, so
  embedded remains the default and the daemon stays opt-in. No
  performance improvement is claimed, and the missing measurements do
  not materially affect G1 acceptance.
- Methodology limits that bound the precision of the deltas, for any
  future default-switch decision: modes ran as separate sequential runs
  rather than interleaved, so order and machine drift confound small
  differences; the provider samples process memory before responding,
  adding measurement latency that is larger in daemon mode (two
  processes); memory is sampled at request receipt, not tracked as a
  peak, and combined working set double-counts shared pages; p95 from
  30 samples is a single order statistic with no variance or interval;
  the output records neither machine, OS, nor binary revision; CPU time,
  first stream-event delivery, cancellation/busy latency, resident
  growth over many sessions, and OS-cache-cold startup are unmeasured
  (the close-out already names several of these). Cross-mode body/log
  equality is asserted by comparing separate run outputs, not by the
  script itself.

## Unverified platform-specific concerns

- My probes ran on Linux only. Windows and macOS behavior rests on CI
  (below) and the implementer's Windows runs. Named-pipe specifics not
  exercised here: overlapped read/write on the duplicated pipe handle,
  EOF/cancel detection through `ReadFile` error mapping, the
  `ERROR_PIPE_NOT_CONNECTED` accept retry, logon-SID ACL and server
  verification, and canonicalized config-root endpoint keys. macOS
  peer-credential checks and the `/tmp` runtime-directory fallback are
  likewise CI-covered only.
- By code inspection only, not reproduced: an accept-loop or
  thread-spawn error terminates the daemon (`serve` propagates the
  error), and a panic inside `serve_client` would leave the control
  thread waiting on a completion flag that unwind never sets, wedging
  the slot while that client stays connected. A 1,000-connection
  connect/close flood under `RLIMIT_NOFILE=16` did not trigger either;
  the daemon survived and served normally. No panic path was found in
  the request handling. These are robustness notes for a later group,
  not G1 blockers.
- The 300 s driver timeout path and the 600 s worker bound were read
  from code, not waited out.

## Verification

- CI run 48934790243 verified directly: 12/12 jobs succeeded
  (test, installer, and lifecycle on Windows, Ubuntu, macOS 15, and
  macOS 15 Intel) at head `4dc9661cb59fd32ade61523c52e9abcc32b13184` on
  `cli-daemon-g1`. This closes the close-out's pending Intel macOS item.
  [GitHub Actions run](https://github.com/black-ether/gev/actions/runs/48934790243)
- 21/21 targeted probes passed locally (Linux) across the three focus
  areas above, plus the second-daemon, stale-socket, and
  connection-flood checks. Provider request counts were asserted in
  every refusal case.
- Production code was not modified and the next group was not begun.
  User acceptance and any merge remain Jo's decision.
