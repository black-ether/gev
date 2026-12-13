# PG4 — Persistent daemon conversations

## Prompt (Jojo, 2026-12-13, verbatim)

> PG3 is accepted. Close and archive the task through Flowork, preserving all evaluation rounds and investigation evidence.
>
> Record the remaining limitations and deferred work, including DNS cancellation, connection-establishment coverage, protocol edge-path coverage, archive-limit separation and the 307/308 cross-origin request-body forwarding concern.
>
> Proceed to PG4 according to the accepted shared-harness-runtime assessment.
>
> Preserve stateless default execution. Persistent conversations must be explicitly selected, with isolated history, stable session identity, distinct turn identities, defined expiry and explicit closure.
>
> Execution remains connection-bound; disconnect cancellation and genuine local transport termination remain intact. Do not implement PG5 or gevh integration.
>
> Before implementation, establish the session-retention, resume, expiry and per-session execution/drain contracts.
>
> Reference actual implementation locations and verification evidence for each completed acceptance criterion.

(The PG3 closure in the first three paragraphs was completed
separately: commit `89c4097`, task archived at
`tasks/archive/2026-12-12-pg3-session-lifecycle/` with the
limitations and deferred work recorded in its closure
section. This file is the PG4 task.)

## Basis

Accepted shared-harness-runtime assessment §6 and §9 PG4
(`tasks/archive/2026-12-12-shared-harness-runtime/assessment.md`),
building on PG3's verified identity/completion model
(protocol v4, `Released`, genuine transport termination).
The assessment's precondition — Jojo's decision on the
statelessness-contract wording before PG4 starts — is
supplied by the prompt above: the stateless default is
preserved verbatim, and persistence is an explicitly
selected per-session property. Nothing in PG4 changes the
default path.

## Requirements

- [ ] Stateless default preserved: an invocation with no
  session selection creates an ephemeral session, runs one
  turn, ends it — byte-for-byte the current behavior in
  both backends (fixture-harness equivalence).
- [ ] Persistence is explicit opt-in only (CLI `--session`);
  no invocation silently creates, resumes, or closes a
  retained session; there is no "last session" state.
- [ ] Isolated history per retained session; a resume
  continues exactly that session's conversation.
- [ ] Stable session identity: one id per retained session
  across all its connections, events, and its single log;
  turn identities `<session>/<n>` distinct, monotonic,
  never reused (including across interruptions).
- [ ] Defined expiry (idle TTL) and explicit closure;
  both end the session exactly once (`session_end` last,
  exactly once).
- [ ] Execution remains connection-bound: a turn runs only
  while its client is connected; disconnect cancels the
  in-flight turn with PG3's genuine local transport
  termination and release semantics intact.
- [ ] Per-session execution/drain contract (below) holds
  under cancellation, timeout, refusal, and error.
- [ ] Protocol change is versioned (v5); stale v4/v5
  combinations refuse cleanly in both directions with
  zero provider requests.
- [ ] No PG5 (connection-independent execution), no gevh,
  no editor adoption.

## Contracts (established before implementation)

### C1. Session retention

- The daemon retains a gev-ai `Session` (with its logger)
  in an in-memory store keyed by the session id, after a
  persistent turn's connection ends. Retention is across
  client invocations **while the daemon lives**; it is not
  durable storage — daemon termination ends all retained
  sessions (see C4 for the `session_end` guarantee scope).
- A session is retained only once at least one turn has
  been **committed** (the shared `Session` commit point:
  refusals and cap warnings commit nothing). A create
  whose first turn is refused before commit retains
  nothing.
- Documents are per-turn data and are never retained: a
  resumed turn's request carries only the new question and
  a fresh document snapshot, exactly as a one-shot request
  does. Provider/model selection likewise remains
  per-invocation (daemon-resolved per connection, PG2).
- The retained session's logger is created at most once:
  on the first turn that requests logging, under the
  session's existing id (log directory and `session_start`
  carry the retained id). One log per session, spanning
  all its turns; later turns never re-attach or replace
  it. A session that is never logged has no log.
- Retention is capped at **64** retained sessions;
  creation beyond the cap is refused explicitly
  (`Failed` … "too many retained sessions"), never by
  silent eviction.
- The daemon remains keyless-only (PG2/G1 contract):
  retained sessions inherit the per-connection resolution
  and refusal rules unchanged.

### C2. Resume

- CLI surface: `gev --session new "question"` creates a
  retained session; the daemon-issued id is printed to
  **stderr only** (stdout stays answer-only).
  `gev --session <id> "question"` resumes. `--session`
  selects the daemon backend (an explicit `--backend
  embedded` combined with `--session` is a usage error;
  `--session` with `-c` is refused, as the daemon backend
  is there).
- Wire: protocol **v5**. The request frame gains an
  optional `session` field: absent = one-shot (today's
  behavior); `{ "create": true }` = create; `{ "id": "…" }`
  = resume. No other frame shapes change.
- Resume of an unknown, expired, or closed id is a clean
  pre-dispatch refusal (`Failed` → `Finished` → `Released`
  envelope, no provider request, nothing created). The
  refusal envelope's `turn_id` names the session's next
  turn id for a known-shape id, as one-shot refusals name
  the would-be turn today.
- A resumed turn is a full turn: fresh per-connection
  resolution and dispatch-time freshness recheck (PG2),
  fresh document, same lifecycle frames (terminal events →
  `Finished` → `Released` → EOF).
- Isolation: a request names at most one session id and
  can observe or affect only that session's history. No
  cross-session reads, merges, or shared history exist
  (§10 of the assessment: ownership ≠ visibility; nothing
  is implemented for cross-session visibility here).

### C3. Expiry

- Idle TTL: a retained session expires **1800 s** after
  its last turn's execution release (creation time if no
  turn has completed). The daemon reads an override from
  `GEV_SESSION_TTL_SECS` at startup (a positive integer;
  invalid values are ignored) — the override exists so
  expiry is probe- and test-verifiable, and is documented
  in the protocol text.
- Expiry is evaluated deterministically at lookup: a
  resume naming an expired id reaps the session and is
  refused as expired. Independently, each newly admitted
  connection opportunistically reaps expired idle
  sessions. There is no reaper thread.
- Reaping is closure: the retained `Session` and its
  logger are dropped, writing `session_end` last and
  exactly once (the existing `AiLogger` drop guarantee),
  with the same totals semantics as one-shot closure.

### C4. Explicit closure

- CLI surface: `gev --close-session <id>` (standalone
  form, daemon backend implied). It connects, sends a
  close frame (`{ "version": 5, "close_session": "<id>" }`,
  distinguished at the existing raw-frame pre-check), and
  reports the outcome on stderr; exit 0 on success.
- Closing a retained idle session drops it (C3's closure
  semantics: `session_end` last, exactly once) and the
  daemon acknowledges with a `{ "closed_session": "<id>" }`
  frame before EOF. Closing an unknown/expired id is an
  error frame (`{ "error": "…" }`), exit 1, and changes
  nothing. Closing is idempotent in effect: a second close
  of the same id is the unknown-id error.
- A close connection is admitted under the same global
  execution slot as any connection (below), so a close
  that arrives while any turn is in flight receives
  `Busy`, exactly like a second ask.
- Daemon termination: retained sessions are in-memory
  only. The daemon has no signal handling today and PG4
  adds none; `session_end` is guaranteed for explicit
  close, expiry, and orderly `serve()` return (the store
  drops with `serve()`'s frame), and is **not** guaranteed
  if the daemon process is killed — the same guarantee
  scope one-shot in-flight turns have today. This is a
  stated limit, not a silent gap.

### C5. Per-session execution and drain

- The **global single execution slot stays** (assessment
  §6): one turn at a time daemon-wide, persistent or not.
  A second connection of any kind receives `Busy` at
  admission while a turn is in flight. One in-flight turn
  per session follows from this.
- Turns remain **connection-bound**: disconnect (EOF or
  cancel byte) cancels the in-flight turn exactly as in
  PG3 — the control watcher sets the cancel flag, the
  worker's transport terminates genuinely, and the
  connection's `Released` follows worker termination.
  PG5's detached execution is not implemented.
- Drain and hand-back: once a session is taken out of the
  store for a turn, it is returned to the store on
  **every** exit path after the worker has been waited on
  (`wait_for_worker`), with `last_used` updated — normal
  completion, cancellation, turn timeout (the existing
  caller-must-cancel rule for `TimedOut` is preserved
  before hand-back), in-drive refusal, and provider error
  alike. Hand-back never depends on `Finished`/`Released`
  delivery, mirroring PG3's cleanup rule.
- History after an interrupted turn is **exactly the
  shared `Session` semantics** the editor already proves:
  a cancellation with partial answer text keeps the user
  message and the partial assistant entry; with no answer
  text the pending user message is popped; a provider
  error leaves the dangling user message. PG4 defines no
  second history policy. Turn numbers are never reused
  after any interruption (`turn_seq` only advances).
- `Released` scoping under persistence: for a persistent
  connection, `Released` still means this connection's
  execution has released — worker terminated, transport
  terminated, permit dropped, and every log record **of
  this turn** written. It does not mean the retained
  session ended: `session_end` is deferred to closure
  (C3/C4). For one-shot connections the v4 meaning is
  unchanged (session drop and log finalization precede
  `Released`). The v5 protocol text states both scopings.

## Plan

- [ ] S1: Contracts and task record (this file); commit.
- [ ] S2: gev-ai/driver enablers — attach-if-absent logger
  for retained sessions, a public session hand-back API
  on the driver, a compile-time `Session: Send` pin;
  tests.
- [ ] S3: Daemon protocol v5 and session store — request
  `session` field, create/resume/close handling, TTL and
  cap, take-out/hand-back on all paths, `Released`
  scoping, protocol module text, MAP.md update; tests.
- [ ] S4: CLI surface — `--session` in the ask grammar,
  daemon-backend implication and embedded/`-c` refusals,
  session-id stderr line on create, `--close-session`
  form; tests.
- [ ] S5: Verification and close-out — full suites,
  fixture-harness equivalence (stateless default),
  black-box probes (resume correctness, isolation,
  expiry, close, drain-while-persistent), CI submission,
  report in this file; stop at the acceptance gate.

## Log

- 2026-12-13: Task created from Jojo's PG4 authorization.
  Contracts C1–C5 established from the accepted assessment
  (§6/§9 PG4) and a full mapping of the current code
  (`Session` commit/cancel semantics, driver ownership,
  daemon serve path, client routing) before any
  implementation. Code facts the contracts rely on:
  `Session` is `Send` and already multi-turn (the editor
  holds one across turns); `drive()` is per-turn in shape;
  the logger spans turns iff attach becomes attach-if-absent;
  the daemon's store seam is `serve()`'s `Arc` state.
