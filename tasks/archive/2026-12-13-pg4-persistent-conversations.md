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

- [x] Stateless default preserved: an invocation with no
  session selection creates an ephemeral session, runs one
  turn, ends it — byte-for-byte the current behavior in
  both backends (fixture-harness equivalence).
- [x] Persistence is explicit opt-in only (CLI `--session`);
  no invocation silently creates, resumes, or closes a
  retained session; there is no "last session" state.
- [x] Isolated history per retained session; a resume
  continues exactly that session's conversation.
- [x] Stable session identity: one id per retained session
  across all its connections, events, and its single log;
  turn identities `<session>/<n>` distinct, monotonic,
  never reused (including across interruptions).
- [x] Defined expiry (idle TTL) and explicit closure;
  both end the session exactly once (`session_end` last,
  exactly once).
- [x] Execution remains connection-bound: a turn runs only
  while its client is connected; disconnect cancels the
  in-flight turn with PG3's genuine local transport
  termination and release semantics intact.
- [x] Per-session execution/drain contract (below) holds
  under cancellation, timeout, refusal, and error.
- [x] Protocol change is versioned (v5); stale v4/v5
  combinations refuse cleanly in both directions with
  zero provider requests.
- [x] No PG5 (connection-independent execution), no gevh,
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

- [x] S1: Contracts and task record (this file); commit.
- [x] S2: gev-ai/driver enablers — attach-if-absent logger
  for retained sessions, a public session hand-back API
  on the driver, a compile-time `Session: Send` pin;
  tests.
- [x] S3: Daemon protocol v5 and session store — request
  `session` field, create/resume/close handling, TTL and
  cap, take-out/hand-back on all paths, `Released`
  scoping, protocol module text, MAP.md update; tests.
- [x] S4: CLI surface — `--session` in the ask grammar,
  daemon-backend implication and embedded/`-c` refusals,
  session-id stderr line on create, `--close-session`
  form; tests.
- [x] S5: Verification and close-out — full suites,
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

## Close-out (2026-12-13) — implemented, awaiting evaluation/acceptance

Implementation head: `0ed700c` (S1 `9ec33f7`, S2 `5e10814`
+ Send-pin follow-up `9f39222`, S3/S4 `271634b`, tests
`0ed700c`). One correction to the record: the S2 commit
message claims the `Session: Send` pin, but the pin
itself landed in `9f39222` — the S2 message overclaimed
and the follow-up commit says so.

### Evidence per acceptance criterion

- **Stateless default preserved.** The external fixture
  harness (`scripts/measure-cli-daemon.py`, samples 1)
  re-run against the PG1-era baselines in embedded,
  cold-daemon and warm-daemon modes: provider request
  fingerprints and log event-kind sequences **identical
  in all three modes** (EQUIVALENT ×3). The in-repo
  daemon equivalence test also passes unchanged.
- **Explicit selection only.** `--session` in the ask
  grammar (`cli/src/main.rs` `parse_ask_args`); it
  selects the daemon backend, and against an explicit
  `--backend embedded` it is a usage error
  (`session_selection_refuses_an_explicit_embedded_backend`).
  No implicit resume or "last session" state exists:
  the daemon store is keyed only by the named id
  (`cli/src/daemon.rs` `SessionStore`).
- **Isolated history.** `daemon_persistent_sessions_are_isolated`:
  two created sessions interleaved; each resume's
  provider body holds only its own session's history.
- **Stable identity, distinct turns.** The retained
  `Session` object itself is stored (`RetainedSession`),
  so id, history, `turn_seq` and logger are one
  continuing identity; the drain test's log shows
  `turn_start` turn ids [1, 2] across a killed-client
  interruption (never reused), and the resume test's
  single log carries the one session id on every record.
- **Retention and resume.** `daemon_persistent_session_resumes_with_history_and_closes`:
  create prints `gev: session <id>` to stderr only
  (stdout answer-only); the resume's provider body
  contains the first question, the first answer and the
  second question; one log spans both turns with no
  `session_end` while retained. Retention requires a
  committed turn (`Driver::committed_turns`, daemon
  release path); the store cap is 64
  (`MAX_RETAINED_SESSIONS`, refused explicitly —
  code-enforced, not probe-verified at the cap).
- **Expiry.** `daemon_persistent_session_expires_after_the_idle_ttl`
  (daemon started with `GEV_SESSION_TTL_SECS=1`): the
  post-TTL resume is refused "has expired", the reaped
  log ends with `session_end`, no provider request is
  made. Unit pin: `retained_session_expiry_and_sweep`.
  Default TTL 1800 s (`session_ttl`).
- **Explicit closure.** `--close-session <id>`
  (`cli/src/main.rs` dispatch, `daemon::close_session`,
  `close_retained`): the resume/close test observes
  `session_end` last and exactly once after close, and
  a post-close resume refuses with no provider request;
  `daemon_unknown_session_resume_and_close_refuse` pins
  the unknown-id refusals for both resume and close.
- **Connection-bound execution and drain.**
  `daemon_persistent_session_survives_a_killed_client_turn`:
  client killed mid-stream on a retained session;
  admission probe shows execution released within the
  5 s bound (PG3's bound); the session is handed back
  and resumes with the interrupted turn's partial
  answer in history (the shared `Session` cancel
  semantics) and turn ids continuing. Hand-back is on
  every exit path after `wait_for_worker` in
  `serve_client`, including the pre-dispatch resolution
  refusal (which returns the session unchanged).
- **Protocol versioning.** VERSION 5 (`daemon.rs`),
  request `session` field required-and-nullable, close
  frame distinguished at the raw-frame pre-check. The
  retargeted raw-frame tests pass: identity
  (`daemon_events_and_log_share_one_session_identity`,
  admission version 5), cancel order, prompt, and the
  stale-client refusal (a version-3 request against the
  version-5 daemon refuses with zero provider requests).
  The client-side stale check is the unchanged
  admission code from PG3.
- **No PG5 / no gevh / no editor change.** No detached
  execution, no reattach frames, no editor code touched
  (editor suite at baseline counts, below).

### Suites (Linux, this machine, 2026-12-13)

- gev-ai: 297 lib + 29 integration = 326 — the PG3/E3
  baseline exactly. (The gevcard `nobody` test needs a
  traversable TMPDIR; it fails under a home-directory
  TMPDIR and passes under `/tmp` — the same evaluator
  environment artifact E3 recorded, not a regression.)
- gev-cli: bin 152 passed + 2 ignored; integration 97
  total (cli_ask 11, cli_command 13, cli_delegate 27,
  cli_model 4, cli_pipes 38, cli_recovery 1, cli_setup
  3). Against the PG3/E3 counts (bin 150 + 2 ignored;
  integration 91 with cli_pipes 32) the only growth is
  PG4's: +2 bin unit tests and +6 cli_pipes tests.
  **Correction (later on 2026-12-13):** the first
  close-out draft of this section reported the cli
  suite as fully green with bin "154 passed" — that
  was read from truncated output of a run that in fact
  had one failure, `help_is_terse_and_does_not_advertise_the_delimiter`:
  the three `--session` help lines added in S4 pushed
  HELP past Jojo's 20-line terseness pin. Fixed in
  `4e0d855` (help compressed back to 20 lines — the
  `-c` pair merged, the session forms on one line —
  and the pin extended with the PG4 forms), then the
  full cli suite was re-run to an untruncated log:
  exit 0, every target ok, counts as stated above.
- gev-editor: 602 lib + 25 integration = 627 — baseline
  exact. rrg root: 259 passing. No new build warnings
  (the two warnings present are pre-existing at the
  PG3 head).

### Not verified

- CI for the implementation head `0ed700c` (help fix `4e0d855`): run
  **49076653146**, submitted on push, status **queued**
  at close-out (per Flowork: submitted, not polled).
  Acceptance should confirm it green.
- Windows/macOS behavior of the v5 daemon paths rests
  on that CI run; locally everything above is Linux.
- The 64-session retention cap is enforced in code and
  stated in the protocol text but was not driven to
  the cap by a test.
- Daemon-kill guarantee scope for retained sessions is
  as contracted in C4 (no signal handling added).

Status: **awaiting evaluation and Jojo's acceptance**
(the assessment requires evaluation for this public
contract change, plus the contract-wording decision —
supplied in the prompt and recorded in C1–C5).

## Independent evaluation E1 (2026-12-13) — accept

Evaluated revision: `b4a6b32` (tip of `cli-daemon-g1` at
evaluation time; implementation `0ed700c`, help fix
`4e0d855`, count correction `b4a6b32`). Basis: the accepted
shared-harness-runtime assessment (§6, §9 PG4, §10) and
contracts C1–C5 above, read before the close-out.
Accepted PG3 baseline: `d5f20c4` (E3 accept `4cd9abe`).
Method: independent black-box probes against the actual
v4 (`d5f20c4`) and v5 (`b4a6b32`) binaries with counting
stub providers — 75/75 checks passed, plus a 300 s
turn-timeout probe — and local suite re-runs. No
production changes were made by the evaluator.

**Verdict: accept.** No contract violation was found.
The reservations below are deliberate limitations or
documentation gaps for Jojo to schedule or waive; none
reopens C1–C5. Status remains awaiting Jojo's
acceptance; no PG5, no merge.

### Verified per point

1. **Stateless default preserved.** Same stub scenarios
   against v4 and v5 daemons (logged bare ask, piped
   document, provider 500, unknown-provider refusal) and
   embedded: exit codes, stdout, stderr, complete
   provider bodies, and normalized log payloads
   identical. A second one-shot carries no history of
   the first.
2. **Explicit create/resume/close.** `--session new`
   prints the id to stderr only (stdout answer-only);
   resume continues exactly that session (provider body
   = own q1/a1/q2); two interleaved sessions isolated;
   unknown-id resume, `--session` without value,
   `--backend embedded --session`, and `-c --session`
   all refuse with zero provider requests; invalid wire
   selections (create+id, neither) refuse pre-dispatch.
   No implicit/"last session" selection exists.
   Concurrent resume and close during an in-flight turn
   both receive `Busy`, zero provider requests, and the
   session is intact afterwards. Log turn ids monotonic,
   never reused across interruptions.
3. **Ownership/hand-back.** Session resumable after
   success, provider error (dangling user message kept,
   per C5), config refusal (refused question absent
   from history, zero provider requests), partial-answer
   cancel (partial kept), silent cancel (pending user
   popped), client kill (partial and silent), DONE
   held-open, and the 300 s turn timeout (TimedOut at
   300.1 s, resume succeeds, silent question popped).
   Create whose first turn is resolve-refused prints no
   id, creates no log, retains nothing; create whose
   first turn provider-errors is retained and resumable.
4. **PG3 semantics under persistence.** Raw-frame order
   Finished → Released → EOF on create, in-band cancel
   on a resumed turn (Cancelled, then Finished →
   Released), and refusal envelopes; provider-side
   socket closure observed promptly after client kill
   mid-partial; no `session_end` while retained —
   Released ends the execution, not the session.
5. **Expiry/closure/cap.** TTL override 2 s: resume
   after TTL refused "has expired" with zero provider
   requests, `session_end` last exactly once, close
   after expiry errors; opportunistic sweep on a
   one-shot admission reaps and writes `session_end`;
   TTL refreshes from a resumed turn's release. Double
   close errors, resume-after-close refuses, closing
   one session does not affect another. Cap driven for
   real: 64 sessions created, 65th refused explicitly
   ("too many retained sessions", zero provider
   requests), capacity recovered after one closure.
6. **Provider/model/policy change.** Resume with
   `--provider Beta`, with `--model` override, after a
   context-policy change (view → full, fresh document),
   and after editing the config to a different provider
   all take effect on the resumed turn — and in every
   case the **full retained history is transmitted to
   the newly selected provider**, including document
   context embedded in the first turn's assembled user
   message. This follows jointly from C1 (provider
   selection per-invocation, daemon-resolved) and
   history retention, so it is not a contract
   violation; but it is **not documented** in the help
   text or protocol text, and C1's "documents are
   per-turn data, never retained" is true only of the
   snapshot, not of the assembled message history
   retains. Recommendation: state explicitly, where
   `--session` is documented, that resuming sends the
   conversation history (including earlier document
   context) to whichever provider the resumed turn
   resolves to. Jojo's call whether that wording is a
   follow-up or a condition.
7. **Logger lifecycle.** No log until logging is
   enabled; enabling on turn 2 creates exactly one log
   under the retained id, `session_start` once, log
   turn ids [2, 3] with no backfill of turn 1;
   cancelled turns log and continue; `session_end`
   last exactly once on close. A create that never
   commits (empty-model in-drive refusal) leaves a
   finalized one-session log (`session_start` →
   `session_end`) under an id that was printed but
   retains nothing — consistent, if slightly orphaned.
8. **Resources.** Daemon threads/fds flat (1 thread,
   5 fds) across 64 retained sessions, 20 resumes + 8
   cancels on one session, expiry sweeps, and
   close-all; RSS rises ~9.8 → ~16.6 MiB on first use
   and plateaus (allocator retention, not per-session
   growth). Retained history itself is unbounded per
   session and retransmitted in full every turn (20
   turns verified) — a stated-shape limitation, not a
   leak; context management is out of scope here.
9. **v4/v5 compatibility, actual binaries both
   directions.** v4 client → v5 daemon and v5 client
   (one-shot, `--session new`, `--close-session`) → v4
   daemon all refuse cleanly "incompatible AI daemon
   protocol version" with zero provider requests; raw
   v4 frame → v5 daemon and raw v5 frame → v4 daemon
   likewise (Failed → Finished → Released where an
   envelope is carried). No silent field dropping.
10. **Counts, help, CI.** Local re-runs match the
    corrected close-out exactly: gev-ai 297 lib + 29
    integration = 326 (default TMPDIR); gev-cli bin
    152 + 2 ignored, integration 97 (11/13/27/4/38/1/3,
    home-disk TMPDIR); gev-editor 627 and rrg 259 by
    test listing (both untouched by PG4). `--help` is
    20 lines, session forms present on one line, `-c`
    pair merged — the terseness pin holds. CI run
    49078373992 at exact `b4a6b32`: **completed
    success, 12/12 jobs** (test/installer/lifecycle ×
    ubuntu/windows/macos-15/macos-15-intel), observed
    directly, superseding the close-out's queued note.

### Limitations and minor findings (non-blocking)

- Cross-provider history transmission (point 6):
  deliberate by contract composition, undocumented
  user-facing; document-context-in-history likewise.
- Unknown/closed-id resume refusal envelope carries
  turn id `<id>/1` even if that session had later
  turns (expired-id refusal correctly names the next
  turn). The session is gone, so nothing is corrupted,
  but the envelope reuses an identity the session
  already used.
- Opportunistic expiry sweep runs on ask admissions;
  a close-frame connection and stale/invalid frames do
  not sweep other expired sessions, so C3's "each newly
  admitted connection" is slightly narrower in
  practice. Lookup-time expiry is exact regardless.
- TTL `last_used` refreshes on in-drive refusals
  (drove) but not on resolve/freshness refusals;
  either is defensible, the asymmetry is unpinned.
- Protocol text still says "The version-4 client
  consumes `Finished`…" and describes Released with
  driver-drop/`session_end` before the persistent
  exception; wording hygiene only.
- Daemon-kill `session_end` scope, in-memory-only
  retention, global single slot, and unbounded history
  are contracted limits (C1/C4/C5), verified as
  stated, not gaps.
- Windows/macOS v5 behavior rests on CI 12/12 at the
  exact head; evaluator probes are Linux-only.
  DNS-phase cancellation remains the PG3-recorded
  limitation; PG4 introduces no transport regression
  observed here.

## Closure (2026-12-13)

Accepted by Jojo on 2026-12-13, following Hana's E1
evaluation of the implementation (verdict: accept),
preserved in full in the "Independent evaluation E1"
section above. This file is archived as the task's
record.
Final CI state, superseding the "queued" note in the
close-out: run **49078373992** for the final head
`b4a6b32` completed **success, 12/12 jobs** (verified
via `gh`), including the macOS legs that were still
queued at close-out.

### Documented behavior: provider changes within a retained session

Recorded at Jojo's direction on acceptance, and
preserved deliberately (also stated in the daemon's
protocol text in `cli/src/daemon.rs`): resolution is
per connection (PG2), so a resume may select a
different provider or model than earlier turns used.
The session's history belongs to the session, not to
the provider that produced it — the full history is
transmitted to the newly selected provider, including
user messages that carry previously attached document
context (the assembled first message and fetched NEED
content). Switching providers mid-conversation never
truncates or re-assembles history. PG4 was not
expanded to add context management or additional
session policies around this.

### Remaining non-blocking findings and limitations

- The 64-session retention cap is enforced in code and
  stated in the protocol text but was not driven to
  the cap by a test.
- Retention is in-memory only: daemon termination ends
  all retained sessions, and a killed daemon does not
  guarantee `session_end` for them (no signal handling;
  the C4 guarantee scope).
- The idle TTL is a daemon-startup setting (default
  1800 s, `GEV_SESSION_TTL_SECS` override), not a
  per-session policy; no other session policies exist.
- The client-side stale-version refusal is the
  unchanged PG3 admission check; there is no in-tree
  v4 daemon left to probe that direction against.
- Cross-provider history transmission (above) is
  documented behavior, not a defect; any future
  context management is a separate, unassigned topic.
