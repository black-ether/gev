# PG5 — detached execution

Agent: Ether
Started: 2026-12-13 (original implementation; the exact
  start time was not recorded — this field postdates it).
  E1 corrective round: 2026-12-13T18:38:42+08:00
Completed: 2026-12-13T18:53:39+08:00 (E1 corrective round)

## Report

- Outcome: done (implementation and local verification
  complete; stopped at awaiting-evaluation)
- What changed: protocol v6 detached execution —
  `--detach` dispatches a turn to a daemon-owned
  execution that survives its consumers; `gev --attach
  <turn-id>` replays/follows it; `gev --cancel-turn
  <turn-id>` is its only cancellation; attach/cancel
  are served on a never-Busy control endpoint.
- How: an execution registry in the daemon owns the
  driver, permit, per-execution event buffer and
  sequence, and the PG3 release sequence; consumers
  (the dispatch connection first) pump the buffered
  stream and detach — never cancel — when their
  connection ends.
- Left over: CI for the final head `61a0037` (run
  49090632468) submitted and queued, not yet green —
  acceptance should confirm it, especially the
  Windows jobs (see the CI note in the close-out).
  The 64-execution capacity is code-enforced, not
  probe-verified at the cap. No PG5 follow-up work is
  authorized beyond evaluation.
- Binary size: release `gev` 13,436,560 → 13,560,400
  bytes (+123,840, +0.9%), Linux x86-64, measured
  before the first edit and at the final head.

Status: done — accepted by Jojo 2026-12-13, archived
  (see the Closure section at the end of this file)
Branch: cli-daemon-g1

## Prompt (Jojo, 2026-12-13, verbatim)

> PG4 is accepted. Close and archive the task, preserving Hana's E1 evaluation and evidence.
>
> Document that changing providers within a retained session transmits the existing conversation history, including previously attached document context. Preserve this behavior.
>
> Record the remaining non-blocking findings and limitations. Do not expand PG4 to implement context management or additional session policies.
>
> Proceed to PG5 according to the accepted shared-harness-runtime assessment.
>
> Before implementation, establish the contracts for:
> - Execution ownership independent of client connections.
> - Explicit detachment versus cancellation.
> - Reattachment to an active or completed execution.
> - Event ordering, replay, and recovery of missed events.
> - Runtime resource ownership and execution-release guarantees.
> - Preservation of existing one-shot and connection-bound behavior by default.
>
> Preserve PG1–PG4 guarantees. Do not introduce concurrent execution scheduling, sub-agent orchestration or gevh integration unless explicitly authorized by the accepted assessment.
>
> Establish the contracts before production changes and reference implementation locations and verification evidence for each acceptance criterion.
>
> Stop at awaiting-evaluation.

Basis: the accepted shared-harness-runtime assessment
§6/§9 PG5 (archived at
`tasks/archive/2026-12-12-shared-harness-runtime/assessment.md`):
connection-independent execution, detached execution
only — a dispatched turn runs to completion even if
its client disconnects; cancellation becomes an
explicit operation; the turn's events are retained
for reattachment and later result retrieval. Depends
on PG3's execution identity and release semantics
(accepted, archived) and PG4's retention (accepted,
archived). gevh integration is a separate later
decision, not part of this group. No concurrent
execution scheduling, no sub-agent orchestration.

PG4's closure (the first three paragraphs of the
prompt) is complete at `7746759`: the task is archived
with Hana's E1 evaluation preserved in full, the
cross-provider history-transmission behavior is
documented in the archived task and in the daemon's
protocol text, and the remaining findings are recorded
there (Hana's E1 limitations list plus the closure's).

## Requirements

- [x] A turn dispatched with detachment selected runs
      to completion even if its client disconnects
      (assessment §9: the probe).
  - Where: `cli/src/daemon.rs`, `serve_detached` +
    `Execution` registry; `pump` (consumer detach).
  - Evidence: `daemon_detached_turn_completes_after_client_death_and_attach_collects`
    (killed client, Busy admission while running,
    completion after the provider answers).
- [x] Cancellation of a detached turn is an explicit
      operation naming its turn id, with PG3's
      release guarantee and bound.
  - Where: `cancel_execution` (control endpoint),
    `Execution.cancel` read by the drive's
    `cancelled` closure; CLI `--cancel-turn`.
  - Evidence: `daemon_cancel_turn_releases_a_detached_execution`
    (Ready within the 5 s bound after cancel).
- [x] A client can reattach to an active or completed
      detached execution and receive the full ordered
      event stream and the same final answer the log
      records.
  - Where: `attach_consumer`, `attach_over_ipc`;
    CLI `--attach`.
  - Evidence: the disconnect probe's attach phase
    (stdout == the stub reply == the log's recorded
    answer, same session/turn identity).
- [x] Missed events are recoverable: reattachment can
      resume from a named sequence position.
  - Where: attach frame's `after_sequence`, honored
    in `attach_consumer` against the buffered frames.
  - Evidence: `daemon_attach_replays_events_after_the_named_sequence`
    (replay from sequence 3, contiguous, Finished →
    Released).
- [x] One-shot and PG4 connection-bound behavior is
      preserved by default (no detachment selected →
      no change; harness equivalence holds).
  - Where: the `request.detach` branch in
    `serve_client` is the only new dispatch path.
  - Evidence: fixture harness EQUIVALENT in embedded /
    cold / warm modes vs the PG1 baselines; all
    PG3/PG4 tests green. 
- [x] PG1–PG4 guarantees preserved: answer-only
      stdout, identity, freshness, provider refusal
      honesty, PG3 release semantics, PG4 retention
      semantics.
  - Evidence: full suites (close-out counts); the
    detach dispatch sits after the unchanged
    resolution + freshness recheck, and its release
    sequence is PG3's order performed by the
    executing thread; a detached turn on a retained
    session hands the session back at completion.
- [x] No concurrent execution scheduling, no
      sub-agent orchestration, no gevh integration.
  - Evidence: the execution holds the single global
    permit from dispatch to release (Busy admission
    asserted in the disconnect probe); no scheduler
    or gevh code exists in the change.
- [x] Each acceptance criterion is verified with
      implementation locations and evidence in the
      close-out; the task stops at awaiting-evaluation.
  - Evidence: the close-out below; final CI run
    49090632468 submitted (queued at close-out).

## Contracts (established before implementation, per the prompt)

### D1 — Execution ownership

A turn dispatched with detachment selected is owned
by the daemon, registered in an execution registry
keyed by turn id (`<session_id>/<turn_seq>` — PG3's
identity, assigned at driver creation). The registry
entry owns, for the execution's life: the driver and
its session, the execution permit, the event buffer
and its sequence (D4), the cancel flag (D2), and the
completion record. The dispatching connection is the
execution's first consumer, not its owner: its
departure changes nothing about the execution's
lifetime. At completion the execution itself performs
the PG3 release sequence (D5), hands its session back
to the PG4 store (retained session) or drops it
(one-shot), and only then marks its record completed.

### D2 — Explicit detachment versus cancellation

Detachment is selected per turn at dispatch
(`detach: true` in the request; CLI `--detach`,
daemon backend only). For a detachment-selected turn,
ANY consumer connection ending — EOF, write error,
client process death — is a detachment: the consumer
is removed and the execution continues unaffected.
Cancellation of such a turn happens ONLY through the
explicit cancel operation (a cancel frame naming the
turn id; CLI `--cancel-turn <turn-id>`), which sets
the execution's cancel flag. The drive loop observes
the flag through the same `cancelled` closure PG3
uses; the worker is cancelled, local transport
genuinely terminates, and the release sequence runs
with PG3's guarantee and bound. For turns WITHOUT
detachment selected, today's semantics are untouched:
the consumer connection ending cancels the turn
(PG3/PG4). The in-band cancel byte remains a
connection-ending signal only; it is never an
execution operation.

### D3 — Reattachment

An attach operation (an attach frame naming the turn
id and a sequence position; CLI `--attach <turn-id>`)
connects a new consumer to a registered execution,
running or completed. At most one consumer is
attached at a time: attaching while a consumer is
attached refuses with an explicit error frame, as do
attaching to an unknown id and attaching to a
completed execution whose record has been collected
or expired. The attached consumer receives the frame
stream defined in D4 and, for a running execution,
stays attached until the execution completes or the
consumer detaches again. Attach is an observation
operation: it never cancels, re-dispatches, or
re-resolves anything.

### D4 — Event ordering, replay, recovery of missed events

A detached execution's events are sequenced per
execution: the sequence counter lives in the registry
entry, not in a connection, and numbers continue
across consumers. The execution appends every frame
it emits (diagnostics, engine events, failures,
`Finished`, `Released`) to its buffer in order. An
attach names `after_sequence`, the last sequence the
consumer already saw (0 = from the start); the daemon
replays buffered events with greater sequence numbers
in order, then streams live events as they are
appended. Replay content and order are identical to
the live stream — the same `SessionEvent` values — so
a consumer that disconnects mid-attach re-attaches
with its last seen sequence and resumes exactly
there, with no loss and no duplication. The daemon
emits the turn id as a diagnostic (`gev: turn <id>`)
at dispatch of a detachment-selected turn; it is the
first buffered event, so the detaching user learns
the id from stderr before leaving and any attach
replays it. Connection-bound turns keep
per-connection sequencing — one connection, one
execution, the same numbers.

### D5 — Runtime resource ownership and execution release

The execution holds the global execution permit from
dispatch until its release sequence completes, so
Busy admission and the single-execution rule are
unchanged while a detached turn runs (no concurrent
scheduling is introduced). The release sequence is
PG3's, unchanged and performed by the execution:
worker terminated, local transport terminated,
session handed back or dropped, turn log finalized —
and only then `Released` appended to the buffer and
the permit dropped, whether or not a consumer is
attached at that moment. A completed record is
retained for replay until a completed attach collects
it (D3) or it expires: expiry uses the session TTL
(1800 s default, `GEV_SESSION_TTL_SECS` at daemon
startup) measured from completion, judged at lookup
with opportunistic sweeping on admissions, as with
sessions. Expiry drops the buffered events; after
that the turn's outcome survives only in its log. A
running execution never expires and its record is
never collected early. Registry capacity is bounded
like the session store (64 records); dispatching a
detachment-selected turn beyond capacity refuses
explicitly before dispatch.

### D6 — Preservation of existing behavior by default

Without detachment selected, behavior is PG1–PG4
exactly: one-shot asks and retained-session turns are
connection-bound, disconnect cancels, no registry
entry is created, and the external fixture harness
stays equivalent in all modes. Protocol version 6:
the request gains a required `detach` field (false
on the default path), and the attach / cancel-turn
frames are distinguished at the same raw-frame
pre-check as the PG4 close frame. Stale version
combinations refuse cleanly with zero provider
requests. The CLI forms: `--detach` in the ask
grammar (no value; selects the daemon backend like
`--session` does, refuses with an explicit embedded
backend and with `-c`), and the standalone forms
`--attach <turn-id>` and `--cancel-turn <turn-id>`
(sole-form rule, like `--close-session`). Attach and
cancel-turn need no provider configuration and make
no provider requests.

## Contract amendments — E1 corrective round (2026-12-13)

Hana's E1 evaluation (below) returned not-yet with
three blocking findings (B1 macOS attach EINVAL and
outcome loss, B2 collection on socket write rather
than receipt, B3 turn-id reuse overwriting an
uncollected record). Jojo directed corrective work
within this task. The amendments below revise D1–D6
before any corrective implementation; the original
contract text above stands as the record of what was
evaluated.

### D1′ — Identity reservation and registry integrity (amends D1, B3)

A detached execution's turn identity is RESERVED at
registration, before the drive begins: the executing
session advances a monotonic high-water mark to the
reserved number, independently of whether the turn
ever commits. A pre-commit refusal or a preset
cancellation therefore burns the number — it is never
reissued to a later turn of that session, and the
record registered under it keeps its own outcome.
When the turn does commit, it commits under the
reserved number, so protocol events and the session
log carry the same identity as before. Reservation is
a property of the session (it survives hand-back to
the PG4 store); committed-turn numbering may gain
gaps where numbers were burned, and no code may
assume committed identities are contiguous. Registry
insertion NEVER silently replaces an existing entry:
registering under an id that is already present
refuses the dispatch explicitly (with reservation
this is unreachable in correct operation; the guard
makes the invariant structural rather than
incidental).

### D2′ — Cancellation outcome (amends D2)

A cancellation observed before the drive begins
(preset cancel) emits an explicit `Cancelled` event
as the turn's outcome, exactly as a cancellation
observed mid-drive does. No cancellation path ends a
turn silently.

### D3′ — Collection by acknowledgement (amends D3, B2)

A completed record is collected ONLY on an explicit
collection acknowledgement from a consumer, never on
socket writes. The acknowledgement is a frame naming
the turn id (`{ "version": 7, "collect": "<turn_id>" }`),
sent on the consumer's own connection after that
consumer has received `Released` and decided the
turn's outcome from `Finished` (see D4′). A consumer
that disconnects at any earlier point — before
reading, mid-replay, after `Finished`, or after
`Released` without acknowledging — leaves the record
in place, re-attachable in full. Attaching with an
`after_sequence` beyond the execution's buffered end
refuses with an explicit error and collects nothing;
a cursor exactly at the end is valid (the consumer
follows completion live).

### D4′ — Acknowledgement timing (amends D4)

The shipped clients (`gev` ask with `--detach`,
`gev --attach`) send the collection acknowledgement
only after `Released` has been received and the
`Finished` outcome decided (the answer or the
failure, including a cancelled turn's `Cancelled`
outcome). The post-`Finished` release wait stays
bounded and observational: if `Released` is not
observed (EOF or timeout after `Finished`), the
decided outcome still returns and NO acknowledgement
is sent — the record stays collectable by a later
attach. Client completion handling after `Finished`
must never fail the decided outcome: shrinking the
read timeout for the release wait is best-effort at
both client sites (B1: macOS rejects `SO_RCVTIMEO`
on a peer-closed socket with EINVAL; the outcome is
already decided and the wait already tolerates EOF
and timeout).

### D5′ — Consumer generations (amends D5)

Each consumer claim on an execution carries a
generation number, incremented at every claim. A
connection watcher may detach only the consumer
generation it watches: a watcher belonging to an
obsolete claim (e.g. a pump that ended by write error
whose blocked read then returns) must not detach a
subsequent consumer. Detachment remains
re-attachable and never cancels (D2).

### D6′ — Protocol version 7 (amends D6)

The collection-acknowledgement frame and the
attach-cursor refusal are wire changes: the protocol
version is 7. Version-6 peers refuse cleanly, as
before. Everything else in D6 stands. The Ubuntu CI
control-socket test helper must select the runtime
directory with the same production-faithful rule as
the main test helper (a valid `XDG_RUNTIME_DIR`,
else `/tmp`) — one shared selection implementation
in the test file, used by both helpers (E1's
test-only finding).

## Corrective plan (E1 round)

- [x] R1: This amendment: contracts D1′–D6′, the
      Agent/Started fields. No production code.
- [x] R2: gev-ai session turn reservation
      (high-water mark, reserve/consume/abandon,
      `next_turn_id` honors it) + unit tests;
      daemon registration wiring + the
      never-overwrite guard.
- [x] R3: Daemon: protocol v7; collection
      acknowledgement (execution ack state,
      generation-scoped watcher parsing frames,
      pump collection only on ack); invalid-cursor
      refusal; consumer generations.
- [x] R4: Clients: ack after `Released` + decided
      outcome at both consumer sites; best-effort
      post-`Finished` timeout shrink at both sites
      (B1); preset-cancel `Cancelled` outcome in the
      driver.
- [x] R5: Regression tests (B1 cancelled-record
      outcome specificity, B2 unread/interrupted/
      unacknowledged attach + invalid cursor, B3
      pre-commit cancellation + subsequent
      execution, reservation unit tests); the
      control-socket helper shares the runtime-dir
      selection; full suites, harness, CI, close-out
      addendum; stop at awaiting-evaluation.

Non-blocking E1 findings recorded for later work (not
addressed in this round, per Jojo's direction):
half-close/stray-byte consumers treated as gone;
`--detach -c …` grammar treats `-c` as question text
(pre-existing PG4 grammar behavior); unbounded
per-record event-buffer bytes; unbounded control
connection threads (reclaimed by the read timeout);
the capacity refusal's provisional identity is
cosmetic.

## Plan

- [x] S1: This task record: prompt, requirements,
      contracts D1–D6. No production code.
- [ ] S2: Daemon: protocol v6 (request `detach`
      field, attach/cancel-turn frames), execution
      registry and detached execution (consumer
      model, event buffer, execution-owned release),
      protocol text, MAP.md. Unit tests.
- [ ] S3: CLI surface: `--detach` in the ask grammar,
      `--attach` / `--cancel-turn` forms, attach
      client consumption. Tests.
- [ ] S4: Integration probes: disconnect-completes
      (the assessment's probe), replay identity,
      missed-event recovery, explicit cancel bound,
      defaults regression.
- [ ] S5: Full local verification, fixture-harness
      equivalence, CI submission, close-out report in
      this file; stop at awaiting-evaluation.

## Log

- 2026-12-13: Task created with contracts D1–D6
  before any production change, per the prompt. PG4
  closure verified complete at `7746759` (archived,
  E1 preserved, cross-provider behavior documented,
  final CI 12/12 recorded in the evaluation).
- 2026-12-13: S2–S4 implemented and pushed; the
  intermediate CI run exposed a Windows build error
  in the control-endpoint thread (listener not
  `Send`), fixed at `61a0037`; S5 verification and
  close-out at `735b4ef`-plus this tick-off. Stopped
  at awaiting-evaluation.
- 2026-12-13: Hana's E1 evaluation landed at
  `a4dca65` (not-yet; B1/B2/B3 blocking). Jojo
  directed the corrective round within this task;
  contracts amended (D1′–D6′) and the corrective plan
  R1–R5 recorded before implementation, per his
  instruction. Agent/Started fields added under the
  new AGENTS.md rule.

## Close-out (2026-12-13) — implemented, awaiting evaluation

Implementation: S2 `aced362` (daemon; the commit also
carries S1's checkbox), S3 (CLI surface, same push),
S4 `23e5892` (probes), Windows build fix `61a0037`
(final head).

### Evidence per acceptance criterion

- **Detached turn completes after disconnect (the
  assessment's probe).**
  `daemon_detached_turn_completes_after_client_death_and_attach_collects`
  (cli/tests/cli_pipes.rs): a `--detach --log` client
  is killed mid-turn against a stalled provider; the
  turn id was already on its stderr
  (`Execution` dispatch diagnostic, `serve_detached`
  in cli/src/daemon.rs); admission stays `Busy` while
  the detached execution runs (it holds the permit,
  D5); when the provider answers, the turn completes
  with no consumer attached and the slot frees.
- **Reattachment delivers the full ordered stream
  and the logged answer.** The same test then runs
  `gev --attach <turn-id>`: exit 0, stdout is exactly
  the stub's reply, and the session log's response
  payload records the same answer text under the same
  session/turn identity. A second attach refuses
  "no detached execution" (the first collected the
  record, D3/D5).
- **Missed-event recovery.**
  `daemon_attach_replays_events_after_the_named_sequence`:
  a raw consumer reads sequences 1–2 and disconnects;
  a control-endpoint attach with `after_sequence: 2`
  receives sequences from 3, contiguous, ending
  `Finished` → `Released`. Replay payloads are the
  buffered bytes themselves (`EventSequence::build`),
  so replay is byte-identical to the live stream. The
  same test pins the stale-version control refusal
  (`{"version": 5, …}` → `{"error": "incompatible …"}`,
  zero provider requests).
- **Explicit cancellation only, with PG3's bound.**
  `daemon_cancel_turn_releases_a_detached_execution`:
  after the dispatching client is killed, the turn is
  still running (disconnect did not cancel it);
  `gev --cancel-turn <turn-id>` exits 0, admission is
  `Ready` within the 5 s probe bound, the cancelled
  record attaches once (non-zero outcome) and is
  collected, and cancelling an unknown id refuses.
  The cancel path is `Execution.cancel` observed by
  the drive's `cancelled` closure in `serve_detached`
  — the same closure semantics as a connection-bound
  turn; the release sequence that follows is PG3's,
  performed by the executing thread (worker wait,
  session hand-back or drop, permit drop, then
  `Released` appended).
- **Defaults preserved (D6).** The fixture harness
  re-run against the PG1-era baselines is EQUIVALENT
  in embedded, cold-daemon, and warm-daemon modes
  (provider fingerprints and log event sequences
  identical). All PG3/PG4 daemon tests pass unchanged
  in behavior (their raw frames were retargeted to
  v6 in S4); no registry entry is created without
  `detach` (the detach branch in `serve_client` is
  reached only on `request.detach` after a successful
  freshness recheck — a recheck refusal on a
  detach-selected turn dispatches nothing and runs
  the ordinary refusal path).
- **CLI surface.** `--detach` in `parse_ask_args`
  (cli/src/main.rs), daemon-backend implication with
  the embedded refusal
  (`detach_selection_refuses_an_explicit_embedded_backend`),
  `--attach` / `--cancel-turn` sole-form arms in
  `run_invocation`, attach/cancel clients in
  cli/src/daemon.rs (`attach_over_ipc`,
  `cancel_turn_over_ipc`, control endpoint key
  derived from the config root). Help stays within
  the 20-line pin, extended with the PG5 forms.

### Suites (Linux, this machine, 2026-12-13, untruncated logs)

- gev-ai: 297 lib + 29 integration = 326 — baseline
  exact (untouched by PG5).
- gev-cli: bin 153 passed + 2 ignored (PG4's 152 + 1
  new Execution unit test); integration 101 total
  (cli_pipes 42 = PG4's 38 + 4 new PG5 tests;
  cli_ask 11, cli_command 13, cli_delegate 27,
  cli_model 4, cli_recovery 1, cli_setup 3), exit 0.
- gev-editor: 627 and rrg root: 259 — baselines
  exact. No new warnings from PG5 code.

### CI note (read carefully)

The intermediate S3 head's run (49089551592) FAILED,
in two distinct ways, both since fixed: (1) the test
jobs failed on the v5→v6 raw-frame retargeting that
had not landed yet — S4 fixed exactly those frames;
(2) the Windows lifecycle/installer/test jobs failed
to BUILD: E0277, the Windows `Listener` is not `Send`
(it owns a raw security-descriptor pointer) and the
first cut moved it into the control thread. Fixed at
`61a0037` by binding the control listener inside its
own thread and reporting the bind result back before
readiness. The local Windows target check cannot run
here (the `ring` build script needs a Windows
toolchain), so the fix is verified by the compiler
error's exact identification of the single offending
site plus the Linux build — the Windows
verification proper rests on the final run: **run
49090632468 for `61a0037`, submitted on push, queued
at close-out** (per Flowork: submitted, not polled).
Acceptance should confirm it 12/12.

### Not verified / limitations

- Windows/macOS behavior of the v6 daemon and the
  control endpoint rests on the pending CI run;
  locally everything above is Linux.
- The 64-execution registry capacity is enforced in
  code (refusal before dispatch, D5) but was not
  driven to the cap by a test — the same status as
  PG4's session cap.
- Detached executions and their records are
  in-memory only: daemon termination ends a running
  detached turn (its connection-bound equivalent
  guarantee scope) and drops uncollected records.
- Attach while a consumer is attached refuses (D3);
  a consumer whose process is frozen (not dead) holds
  its slot until an event write or its connection
  watcher observes the end.

Status: **awaiting evaluation** (the assessment
requires evaluation for this contract change).

## Independent evaluation E1 (2026-12-13) — not-yet

Evaluated revisions: implementation `61a0037`, documentation
head `9f61c1c` (tip of `cli-daemon-g1` at evaluation time;
`735b4ef` and `9f61c1c` touch only this task file). Basis: the
accepted shared-harness-runtime assessment (§6, §9 PG5, §10)
and contracts D1–D6 above, read before the close-out.
Accepted PG4 baseline: `b4a6b32` (E1 accept `69600c6`).
Method: independent black-box probes against the actual v5
(`b4a6b32`) and v6 (`61a0037`) binaries with counting stub
providers and raw IPC consumers, CI run 49090632468 forensics,
and local suite re-runs. No production changes were made by
the evaluator.

**Verdict: not-yet.** Three blocking findings: the macOS
`--attach` collection flow fails deterministically and loses
the outcome (B1); a completed record is collected when its
frames are written to the socket buffer, not when a consumer
receives them, so a consumer dying mid-attach loses the
result — including an attach that is served zero frames
(B2); and a turn id reused after a pre-commit refusal or
preset cancel silently overwrites the previous uncollected
registry record, so attaching to the old id returns a
different turn's stream (B3). Status remains
awaiting-evaluation / awaiting Jojo's acceptance; a
recommendation is not acceptance. No merge, no gevh
integration, no further implementation by the evaluator.

### Blocking findings

**B1 — macOS: `--attach` to a completed execution fails with
EINVAL and the outcome is lost (D3, D4).** CI run 49090632468
(at `61a0037`, 9/12; Windows 3/3) fails
`daemon_detached_turn_completes_after_client_death_and_attach_collects`
on both macOS architectures at cli_pipes.rs:1970: `--attach`
exits 1 with `gev: AI daemon: Invalid argument (os error 22)`
after replaying the turn/asking diagnostics; the answer is
never printed. The doc-head runs (49090711246, 49090727469)
fail identically, and across S4/evaluated/tip runs this is
5 of 6 macOS job-runs — deterministic, not flakiness. Cause,
established from the bare unwrapped error and the code path:
attach is to a completed record, so the pump writes the whole
backlog (…`Finished`, `Released`), marks the record
collected, and the control stream closes; the client then
processes `Finished` and calls
`stream.set_read_timeout(Some(IO_TIMEOUT))?`
(cli/src/daemon.rs:935 in `attach_over_ipc`), and macOS
rejects `setsockopt(SO_RCVTIMEO)` on a peer-closed socket
with EINVAL where Linux tolerates it and the Windows wrapper
stores the timeout locally. The same latent race exists at
daemon.rs:750 (live ask/attach completion). Because the
record was already collected server-side (B2), a retry
refuses unknown: the result survives only in the log. The
cancel test's macOS pass does not verify cancelled-record
attach — it asserts only exit ≠ 0, which this error
satisfies. Fix direction: tolerate failure of the
post-`Finished` timeout shrink at both sites (the outcome is
already decided and the loop already tolerates EOF/timeout
after `Finished`), then re-run macOS CI. Unverified on macOS
until then: production `--attach` from sequence 0 collecting
the answer to stdout, the post-attach log-identity
assertions, and cancelled-record attach semantics.
Daemon-side D1/D2/D5 behavior is verified on macOS (Busy
held, slot freed, cancel release, raw replay after a named
sequence, stale-version refusal).

**B2 — Collection is on socket-buffer write, not receipt;
a consumer dying mid-attach loses the result (D3, D4, D5).**
The pump marks a record collected when its cursor reaches
the end of a completed buffer (cli/src/daemon.rs `pump`),
i.e. after the last frame is written to the kernel, with no
consumer acknowledgement. Reproduced on Linux: (a) attach to
a completed record, wait 0.3 s without reading, close —
re-attach refuses "no detached execution"; (b) attach, read
through `Finished`, close before `Released` — same loss;
(c) attach with `after_sequence` beyond the end (999999) is
served zero frames, silently collects and deletes the
record, and a subsequent attach from 0 refuses. (c) is
unambiguous: nothing was delivered to anyone. (a)/(b)
violate D4's "a consumer that disconnects mid-attach
re-attaches … with no loss" whenever the whole backlog fits
the socket buffer (the common case), and B1 is this loss
happening to the shipped CLI on macOS. A large backlog
behaves correctly (mid-replay disconnect of a 300 KB answer
keeps the record; full re-attach succeeds), which makes the
loss size-dependent. Fix direction: collect only on an
explicit consumer acknowledgement after `Released` (or
retain collected records until expiry), and refuse an
`after_sequence` beyond the buffered end instead of
clamping it into a collection.

**B3 — Turn-id reuse overwrites an uncollected registry
record (D1, D3).** The registry is keyed by turn id
(`<session>/<n>`), but `<n>` advances only when a turn
commits in `Session::send`. A detachment-selected turn in a
retained session that ends before commit — reproduced with
an empty-model configuration (send refuses pre-commit, zero
provider requests) and with a preset cancel racing dispatch
(zero provider requests) — registers and completes a record
under the session's next turn id without advancing it. The
next detached turn in that session reuses the same id and
`serve_detached`'s registry insert silently replaces the
previous uncollected record: attaching to the old id then
returns the replacement turn's stream and answer, and the
refusal/cancel outcome is gone. In PG4 the reused refusal
envelope id was cosmetic because nothing was keyed by it;
the PG5 registry makes reuse destructive and identity-
confusing. Fix direction: never overwrite an existing
registry entry (refuse, or key executions by a unique
execution identity), and/or advance the turn sequence when
an execution is registered.

### CI run 49090632468 (at `61a0037`, 9/12)

Windows passed all three jobs; each failing job
(ubuntu, macos-15, macos-15-intel) failed only in cli_pipes,
41 passed / 1 failed, all other suites green. The macOS
failure is B1 above (production, blocking). The Ubuntu
failure is test-only: `daemon_attach_replays_events_after_the_named_sequence`
panics at cli_pipes.rs:2063 with OS error 2 because the new
helper `daemon_control_socket_path` (cli_pipes.rs:1869)
hardcodes `/tmp/gev-ai-{uid}/…` while production `endpoint()`
(cli/src/daemon/unix.rs:30) selects a valid
`XDG_RUNTIME_DIR` (GitHub Ubuntu: `/run/user/1001`), so the
raw control connect looks in the wrong directory. Production
bind and production attach/cancel clients share `endpoint()`
and are self-consistent — attach/cancel passed on Ubuntu —
and the main test helper already replicates the selection
rule (the PG2 fix); the PG5 control helper is the only
remaining hardcoded-/tmp helper. Reproduced locally
env-only: with a private `XDG_RUNTIME_DIR` the test fails
exactly as in CI; unset, it passes. Classification:
non-blocking for D1–D6 on Linux, blocking only for green CI;
raw replay-after-sequence is unverified on Ubuntu CI until
the helper shares the main helper's runtime-dir selection
(it is verified on macOS and by this evaluation on Linux).

### Verified per priority

1. **Survival.** Clean close, linger-0/RST close, and
   `kill -9` of the CLI client mid-turn: the execution
   completes exactly once (provider count 1), admission stays
   `Busy` while it runs and frees after. A non-reading
   consumer with a 4 MiB answer: the pump's blocked write
   times out and detaches, the execution still completes,
   and a later attach collects the whole answer.
2. **Cancellation.** Disconnect does not cancel (provider
   socket held, still `Busy`); `--cancel-turn` terminates
   the provider socket and frees the slot in ~0.09 s, with
   threads/fds back to baseline. Cancel while attached:
   consumer sees `Cancelled` → `Finished` → `Released`.
   Cancel of completed/unknown ids refuses; the cancelled
   record attaches once and is collected. Preset cancel
   (spammed against a predictable retained-session turn id)
   sends zero provider requests — but see B3 and the
   non-blocking note on its missing `Cancelled` event.
3. **Reattachment/replay.** Attach active and completed;
   three detach/reattach cycles resuming from the last seen
   sequence with no loss or duplication; replayed frames
   byte-identical to the live frames; attach stdout equals
   the stub answer and the log's response payload under the
   same session/turn identity, `session_end` exactly once.
   Second attach after collection refuses.
4. **Ownership races.** Concurrent attach while a consumer
   is attached refuses 30/30. A polling second consumer
   racing the first consumer's mid-stream death (30 trials)
   and write-error death with unread data (25 trials) was
   never spuriously detached. The pump watcher has no
   consumer-generation guard (see non-blocking), but the
   window was not hit in 55 trials and the consequence is a
   re-attachable detach, not a cancellation or loss.
5. **Collection.** Mid-replay disconnect of a large record
   keeps it; initial consumer staying through completion
   collects it and later attach refuses (intended). But B2:
   small records are lost when the attach consumer dies
   unread or after `Finished`, and a beyond-end
   `after_sequence` collects unseen.
6. **Registry identity.** Pre-dispatch refusals
   (unknown session, unknown provider, capacity) register
   nothing and send zero provider requests, with
   `Failed` → `Finished` → `Released`. Repeated detached
   turns in a retained session take `/1`, `/2`, …; a
   committed-then-cancelled turn's id is not reused (`/3`
   cancelled, next `/4`). But B3 for pre-commit endings.
7. **Capacity/resources.** Driven to 64 uncollected records
   for real: the 65th detachment-selected dispatch refuses
   explicitly before dispatch with zero provider requests,
   connection-bound asks still work at capacity, and
   collecting one record recovers capacity. With
   `GEV_SESSION_TTL_SECS=2` a completed record expires and
   attach refuses, while a running execution does not
   expire (cancel still accepted after the TTL). A 6 MiB
   answer is replayed whole; daemon RSS rose ~11.7 → ~29.8
   MiB with the record retained (no per-record byte cap —
   see non-blocking). Threads/fds stable after 40
   detach/collect cycles and after control churn.
8. **PG4 sessions + detached.** Detached create with the
   client killed, attach collects, resume history contains
   q1/a1 exactly once; detached cancel in a session, then
   resume works; concurrent ask during a detached turn is
   `Busy`; close writes `session_end` exactly once.
9. **Control endpoint.** While the permit is occupied:
   attach-refused, unknown attach/cancel, stale-version and
   garbage frames all answer with an error in well under
   2 s; cancel works after 60 control connections and 10
   partial-frame connections; partial-frame connections are
   cleaned up by the 5 s read timeout without client close,
   and fds/threads return to baseline.
10. **Preservation/compatibility.** Stateless daemon and
    embedded scenarios against v5 and v6: exit codes,
    stdout, stderr, complete provider bodies, and normalized
    log payloads identical. Connection-bound disconnect
    still cancels in v6 (transport closed, slot freed).
    Actual v5 client ↔ v6 daemon and v6 client ↔ v5 daemon
    (ask, session, detach, attach, cancel-turn): clean
    refusal, zero provider requests, no partial execution.
    CLI: `--detach` with explicit embedded backend refuses
    (rc 2); `--attach`/`--cancel-turn` sole-form usage
    errors rc 2; help stays 20 lines with the PG5 forms.

### Non-blocking findings

- Ubuntu CI helper hardcodes `/tmp` for the control socket
  (above): test-only, but CI is red at the evaluated head
  until fixed.
- The consumer watcher carries no generation identity: a
  pump that ends by write error sets `consumer = false` and
  `done`, but its watcher, if its blocked read then returns
  EOF/error rather than timing out, still calls
  `note_consumer_gone` on the shared execution; a consumer
  claiming the slot in that window would be detached by the
  old watcher. Not reproduced in 55 race trials; consequence
  is a spurious detach the consumer can re-attach from.
  A generation counter checked in `note_consumer_gone`
  would close it.
- A consumer that half-closes (`shutdown(WR)`) after its
  attach frame, or sends a stray byte, is treated as gone
  and detached after 1–3 frames. The shipped CLI never does
  this and D2 names EOF as detachment, but a raw consumer
  that half-closes after sending its frame is plausible;
  worth documenting or handling.
- Preset cancel ends the drive silently: the record is
  diagnostics → `Finished` → `Released` with no `Cancelled`
  event, so the consumer outcome is the generic "turn ended
  without an answer" (rc 1).
- `--detach -c "…"` (and `--session new -c "…"`, pre-existing
  PG4 grammar) treats `-c …` as question text and dispatches
  it, rather than refusing as D6's wording suggests; only
  `-c` first is refused. The provider body literally
  contains "-c list files".
- Event buffers are unbounded per record: 64 records × an
  arbitrarily large answer are retained until collection or
  the 1800 s TTL (6 MiB answer ≈ +18 MiB RSS retained).
  D5 bounds record count, not bytes.
- Control connections spawn a thread each with no bound
  (10 partial-frame connections: +14 threads/+17 fds),
  reclaimed by the 5 s read timeout; a slow-reading attach
  consumer is detached when a pump write blocks past the
  5 s write timeout (record retained, re-attachable).
- The capacity refusal's envelope carries a provisional
  random session/turn identity even for a resume detach
  (the check precedes session setup); cosmetic.

### Intentional limitations (not findings)

In-memory only: daemon termination ends a running detached
turn and drops uncollected records. One consumer at a time;
the global permit and `Busy` admission are unchanged (no
concurrent scheduling). Uncollected records expire under the
session TTL, after which the outcome survives only in the
log. No gevh integration. The 300 s turn timeout and PG3
transport-termination mechanism were carried forward, not
re-investigated, no regression having been found.

### Not verified

macOS production `--attach` collection (B1) and Windows
behavior beyond CI (Windows CI passed 3/3 at `61a0037`,
including the detached/attach/cancel tests). Detached NEED
document-fetch rounds and the 300 s timeout under detachment
were not separately probed; the drive path is the PG3/PG4
one. Suite counts: close-out counts reconciled against CI
(cli_pipes 42 = 41 passed + 1 failed per failing job) and
local re-runs (gev-cli bin 153 passed + 2 ignored;
cli_pipes 42 total, the 23 `daemon_` tests and
`detach_selection_refuses_an_explicit_embedded_backend`
passing locally with `XDG_RUNTIME_DIR` unset).

## Corrective close-out (2026-12-13) — E1 round, awaiting evaluation

Commits: R1 `e1f1bd1` (contract amendments first),
R2 (session reservation), R3/R4 (protocol v7
implementation), R5 (tests), MAP.md update. Every E1
blocking finding and each of Jojo's six decisions is
addressed; independently verified behavior is
preserved (full suites and harness below).

### Per-decision evidence

1. **B1 — post-`Finished` timeout handling.** Both
   client sites (the ask consumer in `ask_over_ipc`,
   the attach consumer in `attach_over_ipc`) now
   shrink the read timeout best-effort after
   `Finished` (`let _ =`, with the E1 rationale in a
   comment): the outcome is decided before the shrink
   and the release wait already tolerates EOF/timeout,
   so a macOS EINVAL on a peer-closed socket can no
   longer fail a decided outcome. The cancelled-record
   attach test now asserts the SPECIFIC outcome —
   exit 1, stderr `gev: cancelled`, empty stdout —
   not a generic non-zero exit
   (`daemon_cancel_turn_releases_a_detached_execution`).
   macOS verification itself rests on CI (below).
2. **B2 — collection acknowledgement.** `Execution`
   gains an ack state; the pump collects only when
   the full stream was delivered AND the current
   consumer acknowledged (frame
   `{ "version": 7, "collect": "<turn_id>" }` on the
   consumer's own connection, sent by both shipped
   clients only after `Released` was received and the
   `Finished` outcome decided — D4′). Disconnecting
   before the ack — unread, mid-replay, after
   `Finished`, or after `Released` — leaves the
   record re-attachable; all four losses from E1's
   reproduction are pinned by
   `daemon_unacknowledged_attach_never_collects_the_record`,
   which also pins the invalid-cursor refusal
   (`after_sequence` beyond the buffered end errors
   and collects nothing) and the final acknowledged
   collection.
3. **B3 — identity reservation.** `Session` gained a
   reservation high-water mark (`reserve_turn_id` /
   `abandon_turn_reservation`; commits consume the
   reservation or take the next number past the
   high-water, so burned numbers are never reissued
   by any path). The daemon reserves at detached
   registration and settles the reservation after the
   drive; registry insertion refuses on an existing
   key instead of replacing it. Pinned at the unit
   level by gev-ai's
   `reserved_turn_numbers_are_never_reissued` and at
   the protocol level by
   `daemon_precommit_refusal_burns_its_turn_identity`
   (E1's empty-model repro, dispatched raw so the
   refusal record stays uncollected: the next turn
   registers `/3`, and `/2` still returns the refusal,
   never the later answer).
4. **Consumer generations.** Claims carry a
   generation; `note_consumer_gone` / `note_ack` act
   only for the current generation, and the pump's
   watcher parses frames (ack, cancel byte, EOF)
   scoped to its claim. Pinned by the daemon unit
   test `execution_collection_needs_the_current_generations_ack`.
5. **Preset cancellation.** `Driver::drive` emits
   `Event::Cancelled` when cancellation is observed
   before the drive begins (and at the cap-warning
   re-check), instead of returning silently. Pinned
   by `daemon_preset_cancel_emits_a_cancelled_outcome`
   (spam-cancel race against the predictable id; the
   preset branch asserted `gev: cancelled` with zero
   provider requests for that turn — the branch was
   exercised in the local run).
6. **Control-socket test helper.** Both test socket
   helpers now share one runtime-directory selection
   (`daemon_socket_path_for_key`, production
   `endpoint()`'s rule: a valid `XDG_RUNTIME_DIR`,
   else `/tmp`). Verified in the CI-failing
   configuration locally: with a private
   `XDG_RUNTIME_DIR` set, the raw control-endpoint
   tests pass.

### Suites (Linux, this machine, 2026-12-13, untruncated logs)

- gev-ai: 297 lib + 30 integration = 327 (PG5
  baseline 326 + the reservation test). One
  environment artifact on the first run: the
  `gevcard` nobody test failed because the shared
  `/tmp/pg5-ai` TMPDIR had been recreated root-owned
  (mode 770); with its permissions restored the
  suite is fully green — not a code issue.
- gev-cli: bin 154 passed + 2 ignored (153 + the
  generation/ack unit test); integration 104
  (cli_pipes 45 = 42 + the three new tests; the
  rest at baseline).
- gev-editor: 627 and rrg root: 259 — baselines
  exact.
- Fixture harness: EQUIVALENT in embedded, cold,
  and warm modes against the PG1 baselines.
- Release `gev`: 13,560,400 → 13,574,328 bytes
  (+13,928 for the corrective round; 13,436,560 at
  the PG4 baseline).

### CI

Submitted on push for every corrective commit; the
run for the final head is recorded in the delivery
report (per Flowork: submitted, not polled). The
decisive legs are macOS (B1) and Ubuntu (helper
fix) — both were red at the evaluated head and are
the reason for this round; acceptance should confirm
the final run 12/12.

### Not verified / limitations

- macOS and Windows behavior of protocol v7 rests
  on the pending CI run; everything above is local
  Linux (plus the local XDG-configuration run).
- The preset-cancel integration test is a race by
  nature: it asserts the identity invariants on
  every trial and the `Cancelled` outcome on the
  trials where the cancel lands pre-drive (it did
  locally); the mechanism is additionally pinned
  deterministically at the gev-ai level for identity
  and by the drive code path for the outcome.
- Non-blocking E1 findings remain recorded for
  later work in the amendment section; none was
  addressed in this round, per Jojo's direction.

Status: **awaiting evaluation**.

## Independent evaluation E2 (2026-12-13) — accept

Agent: Hana (independent evaluator)
Started: 2026-12-13T20:10:28+08:00 (Jo's approval to
  build/test the fetched head, after the execution-risk
  blocker at the 19:24 CST brief)
Completed: 2026-12-13T20:20:31+08:00

Evaluated revision: `f255934`
(`f25593477d74a3f4645562e53578b3f02bc76be1`, exact tip of
`cli-daemon-g1` at evaluation time; corrective commits
`e1f1bd1`..`f255934` on top of the E1 record `a4dca65`).
Basis: amended contracts D1′–D6′ above, read before the
corrective close-out. Targeted re-evaluation only: all
verified E1 findings carry forward by reference (survival,
explicit cancel, replay/log equivalence, 64-cap, PG4
hand-back, stateless preservation, and the E1 non-blocking
list); the checks below cover the three E1 blockers, the
corrective mechanisms, and the two source-review concerns
in Jo's E2 brief. Method: black-box probes against the
actual v6 (`61a0037`) and v7 (`f255934`) binaries with a
counting stub provider and raw IPC consumers on Linux,
source inspection of both timeout sites / the pump / the
registry, and CI run 49100733409 forensics including both
macOS job logs and the test source they ran. No production
changes were made by the evaluator.

**Verdict: accept.** B1, B2 and B3 are fixed as amended;
consumer generations, preset cancellation, the shared
socket helper and v6/v7 refusal all verify; CI run
49100733409 is 12/12 at the exact head. The two
source-review concerns are real behaviours but neither
violates D1′–D6′ as written — both are recorded below as
non-blocking limitations with the exact contract wording
that bounds them. Status remains awaiting-evaluation /
awaiting Jo's acceptance; a recommendation is not
acceptance. No merge, no gevh integration, no further
implementation by the evaluator.

### Verified per brief item

1. **B1 (macOS attach, both timeout sites).** Both
   post-`Finished` timeout shrinks are best-effort
   (`let _ = stream.set_read_timeout(...)`): the ask
   consumer in `ask_over_ipc` and the attach consumer in
   `attach_over_ipc`, each with the EINVAL rationale; the
   outcome is decided before the shrink and the release
   wait already tolerates EOF/timeout (D4′). CI run
   49100733409 at exact `f255934` is 12/12 success; both
   macOS test jobs (`test (macos-15)`,
   `test (macos-15-intel)`) pass
   `daemon_detached_turn_completes_after_client_death_and_attach_collects`
   and `daemon_cancel_turn_releases_a_detached_execution`.
   Test source confirms these assert actual output, not
   just exit codes: successful attach asserts exit 0 and
   stdout == the stub reply == the log's recorded answer,
   then a second attach refuses as collected; cancelled
   attach asserts exit 1, stderr contains `gev: cancelled`
   specifically, stdout empty, then collected. Linux
   mirror probes reproduce both exactly (answer printed
   exit 0; cancelled record exit 1 / `gev: cancelled` /
   empty stdout; second attach refuses in both cases).
   macOS evidence is CI logs + test source; no local macOS
   black-box was possible.
2. **B2 (collection by acknowledgement, D3′/D4′).**
   Separate Linux checks, each followed by a full
   re-attach proving the record whole: (a) attach-close
   unread, immediately and after 0.4 s — survives;
   (b) interruption after `Finished`, before
   `Released`/ack — survives; (c) full receipt through
   `Released` without ack, then disconnect — survives;
   (d) acknowledgement loss: a truncated ack frame, a
   wrong-version ack and a wrong-turn ack all leave the
   record retrievable whole; ack followed immediately by
   RST collected in 10/10 trials (the ack reached the
   daemon before the reset was processed — true ack loss
   on a Unix socket is indistinguishable from daemon
   receipt once sent, so the truncated/wrong-frame cases
   are the observable loss simulations, and no trial
   produced a partial or wrong-answer state);
   (e) invalid cursors: `after_sequence` at end+1,
   999999 and u64-max each refuse explicitly
   ("beyond the end"), deliver zero event frames and
   collect nothing; a cursor exactly at the end is
   accepted and holds the consumer slot delivering no
   further frames on a completed record (disconnect
   without ack leaves it retrievable); malformed cursors
   (negative, string, float, null, missing) are treated
   as 0 and replay from the start — lenient, recorded
   non-blocking below; (f) successful acknowledged
   collection exactly once: raw ack and CLI `--attach`
   both collect, and every second attach refuses
   "no detached execution … (unknown, collected, or
   expired)".
3. **B3 (identity reservation, D1′).** Pre-commit refusal
   (empty-model detached turn in a retained session,
   zero provider requests, `Failed` outcome, record left
   uncollected) followed by an ordinary connection-bound
   turn and then a detached turn: ids `/2` (refusal,
   burned), `/3` (ordinary), `/4` (detached) — never
   reused; attaching `/2` afterwards returns the
   refusal's own `Failed` stream with no answer, and
   `/4` returns its own answer. Preset cancellation
   (below) followed by ordinary then detached turns:
   same pattern, detached = preset+2, preset record
   still returns its own `Cancelled` stream afterwards.
   Source: `Session::reserve_turn_id` advances a
   monotonic high-water mark at detached registration,
   commits consume the reservation or take the next
   number past the high-water, abandonment burns without
   reissue; registry insertion in `serve_detached`
   refuses on an existing key instead of replacing it,
   so insertion cannot overwrite an earlier record.
   Unit test `reserved_turn_numbers_are_never_reissued`
   passes locally and in CI.
4. **Consumer generations (D5′).** Rapid detach/reattach
   during an active drip: concurrent attach refused
   25/25 while a consumer was attached; polling
   re-attach after the first consumer died mid-stream
   received the whole answer through `Released` in
   25/25 trials, no spurious detach. Write-error races
   (tiny receive buffer, non-reading first consumer,
   close/RST mid-write, polling second consumer):
   12/12 whole-answer completions. Thirty rapid
   attach/detach cycles on a completed record (unread /
   one-frame / full-receipt-no-ack) left it retrievable
   whole, then ack-collected. Source: claims carry a
   generation; `note_consumer_gone` and `note_ack` act
   only for the current generation and a gone-report
   after ack is suppressed; unit test
   `execution_collection_needs_the_current_generations_ack`
   passes locally and on both macOS CI jobs.
5. **Preset cancellation (D2′).** Spam-cancel against
   the predictable next id while dispatching: the
   preset trial (cancel observed before the drive)
   produced `Cancelled` → `Finished` → `Released` with
   provider delta 0 for that turn, counted directly on
   the stub; mid-drive cancel trials showed `Dispatched`
   then `Cancelled` with provider delta 1, as expected.
   The preset record remained attachable with its own
   cancellation semantics after later turns (item 3).
   `preset_cancel_sends_zero_provider_requests` and
   `daemon_preset_cancel_emits_a_cancelled_outcome` pass
   in CI on both macOS jobs and locally (unit leg).
6. **Shared socket helper / XDG_RUNTIME_DIR (D6′).**
   Both test helpers share `daemon_socket_path_for_key`,
   replicating production `endpoint()`'s rule (absolute
   + private 0700 + path-length, else `/tmp`). Black-box
   daemon + `--detach` ask + control operations verified
   under four configurations, sockets at the
   production-rule path in each: valid private
   `XDG_RUNTIME_DIR` (sockets under it), unset (sockets
   under `/tmp`), non-private 0755 `XDG_RUNTIME_DIR`
   (falls back to `/tmp`), relative `XDG_RUNTIME_DIR`
   (falls back to `/tmp`). Ubuntu CI — the leg that
   failed at E1 — is green in run 49100733409.
7. **v6/v7 compatibility (D6′).** Actual binaries both
   directions: v6 client against v7 daemon and v7 client
   against v6 daemon each refuse cleanly
   ("incompatible AI daemon protocol version", exit 1)
   for daemon ask, session create, `--detach`,
   `--attach` and `--cancel-turn`, with zero provider
   requests counted in both directions. Raw v6 and v5
   attach frames to the v7 control endpoint refuse and
   collect nothing (record intact afterwards); a raw v7
   attach frame to the v6 daemon refuses incompatibly
   and delivers no answer.
8. **CI.** Run 49100733409: head
   `f25593477d74a3f4645562e53578b3f02bc76be1`, branch
   `cli-daemon-g1`, completed success, 12/12 jobs
   (test/lifecycle/installer × ubuntu, windows,
   macos-15, macos-15-intel). The evaluated head is the
   branch tip; no separating commits.

### Source-review concerns

**Ack before stdout — limitation within the amended
guarantee, not a violation.** Both shipped clients send
the collection ack inside `ask_over_ipc` /
`attach_over_ipc` immediately after `Released` is
received and the `Finished` outcome decided, and only
then does `main` write the answer to stdout, ignoring
write errors (`let _ = lock.write_all(...)`, exit 0).
Probed deterministically: `--attach` with stdout =
`/dev/full`, `--attach` with a closed stdout fd, and
`--detach` ask with stdout = `/dev/full` all exit 0,
print nothing, and the record is already collected —
re-attach refuses as unknown; the answer survives only
in the log, and only if logging was on. Interruption in
the same window (kill between ack and stdout) loses the
answer the same way, though the window is microseconds.
Judged against the amended wording this is the
contract's chosen boundary, not a breach of it: D3′
defines collection as the consumer's acknowledgement
"sent … after that consumer has received `Released` and
decided the turn's outcome from `Finished`", and D4′
pins the shipped clients' ack to exactly that point —
neither promises user-visible stdout delivery, so the
guarantee is at-most-once after ack, with the client
process as the receiving consumer. It is nevertheless a
real delivery limitation, and the silent exit 0 on an
observable stdout failure is false success. If Jo wants
at-least-once user delivery instead, the fix is to ack
only after a successful stdout write/flush and exit
non-zero on write failure, accepting the opposite
window (kill after printing, before ack → the record
stays and a re-attach duplicates the answer). That is a
guarantee change for Jo to direct, not an E2 blocker
under D3′/D4′ as written.

**Unacknowledged `Released` holder — bounded-resource
limitation, not a violation.** A raw consumer that read
through `Released` and then held the connection without
acknowledging left the pump waiting indefinitely (no
timeout in the pump's condvar wait; the watcher polls
the socket every 100 ms). Measured on the daemon:
threads 2 → 4 and fds 7 → 9 while held (pump + watcher
+ socket pair), returning to base after disconnect or
a late ack. The execution permit and session are
already released — an ordinary ask completed in 0.01 s
while held — so what is held is the consumer slot, the
record's frames, and two threads. A second attach while
held refuses "already has an attached consumer" (D3's
one-consumer rule). Expiry is not blocked by the hold:
with `GEV_SESSION_TTL_SECS=3`, a re-attach attempt after
the TTL swept the record and refused as expired even
though the holder was still connected; the holder's
late ack then ended the orphaned pump cleanly.
Disconnect before expiry unblocks re-attachment with
the record whole (verified). No contract bound is
violated — D5 sets expiry from completion judged at
lookup/sweep, and neither D3′ nor D5′ bounds how long a
consumer may hold — but each held record pins two
threads indefinitely, bounded only by the 64-record cap
and TTL sweeping on later admissions. An idle timeout
for a post-`Released` unacknowledged consumer would
bound this if Jo wants it; non-blocking.

### Non-blocking findings

- Malformed `after_sequence` values (negative, string,
  float, null, missing) silently default to 0 and replay
  from the start instead of refusing as invalid. No loss
  results — the consumer receives the full stream before
  any ack can collect — but the cursor is misread rather
  than refused, unlike the beyond-end case D3′ pins.
- The ack is trusted, not gated on delivery: a raw
  consumer that acks a completed record before reading
  any frame collects it unseen (the pump delivers to the
  socket buffer, then collects on `completed && acked`).
  D3′ defines the ack as sent after receipt; the daemon
  cannot observe receipt, and the shipped clients obey
  the timing, so this is a protocol-trust boundary — a
  consumer can only collect its own record early.
  (An early ack during a running execution did not
  collect: the record remained retrievable whole.)
- A cursor exactly at the buffered end of a completed
  record is accepted but delivers no frames and no
  `Released`; the consumer holds the slot until it
  disconnects or acks blind. Consistent with D3′ ("a
  cursor exactly at the end is valid — the consumer
  follows completion live"), but on a completed record
  nothing will ever arrive.
- E1 non-blocking findings carry forward unchanged
  (half-close/stray-byte consumers, `--detach -c`
  grammar, unbounded per-record buffer bytes, unbounded
  control-connection threads, cosmetic capacity-refusal
  identity).

### Not verified

- macOS black-box beyond CI: B1's macOS evidence is the
  two macOS CI job logs at the exact head plus the test
  source they ran; no local macOS run was possible.
  Windows likewise rests on CI 3/3 in run 49100733409.
- True acknowledgement loss after the daemon has read
  the ack frame is indistinguishable from receipt on a
  Unix socket; the observable loss simulations
  (truncated, wrong-version, wrong-turn, RST race) are
  what item 2 reports.
- The unacknowledged-holder wait has no timeout to
  measure against; "indefinite" is source-established
  (condvar wait, 100 ms watcher poll) with bounded
  observation, and expiry was verified at a 3 s TTL,
  not the 1800 s default.
- Detached NEED rounds and the 300 s timeout under
  detachment remain unverified, as at E1; the full E1
  matrix was not repeated, per the brief.

Status: **awaiting Jo's acceptance** (E2 verdict:
accept). No production changes, no merge, no gevh
integration by the evaluator.

## Closure (2026-12-13)

Accepted by Jojo on 2026-12-13, following Hana's E2
evaluation (verdict: accept, at `f255934`, CI run
49100733409 12/12), preserved in full above together
with E1 (not-yet, B1/B2/B3) and the corrective
contracts D1'–D6' that superseded D1–D6 for the
corrected behaviors. This file is archived as the
task's record at
`tasks/archive/2026-12-13-pg5-detached-execution.md`.

### Remaining non-blocking findings and limitations

Carried forward from E1/E2, recorded for later work;
none blocks acceptance and none is addressed here:

- Ack-before-stdout delivery boundary (E2
  source-review): the shipped clients acknowledge
  collection after `Released` and the decided
  `Finished` outcome, before the answer is written to
  stdout; a stdout failure or a kill in that window
  loses the printed answer (it survives only in the
  log, if logging was on), and a stdout write failure
  still exits 0. Changing this is a guarantee change
  (at-least-once user delivery vs duplication on
  re-attach) for Jojo to direct separately.
- An unacknowledged consumer that has read through
  `Released` can hold its consumer slot, its record
  and two threads indefinitely (no pump timeout);
  the permit and session are already released, expiry
  still sweeps the record at lookup, and disconnect
  unblocks re-attachment with the record whole. An
  idle timeout for such a holder is unimplemented.
- Malformed `after_sequence` values (negative,
  string, float, null, missing) silently default to
  0 and replay from the start, rather than refusing.
- The collection ack is trusted, not gated on
  daemon-observable delivery: a raw consumer can ack
  a completed record before reading and collect it
  unseen (protocol-trust boundary; shipped clients
  obey the D3'/D4' timing).
- A cursor exactly at the buffered end of a
  completed record is accepted, delivers no frames
  and no `Released`, and holds the slot until the
  consumer disconnects or acks blind.
- E1 non-blocking findings unchanged: half-close /
  stray-byte consumers treated as gone; `--detach -c`
  (and `--session new -c`) grammar treats `-c` as
  question text; per-record event-buffer bytes are
  unbounded (record count is capped at 64); control
  connections spawn unbounded threads (reclaimed by
  the 5 s read timeout); the capacity refusal's
  provisional identity is cosmetic.
- Intentional limitations stand: detached executions
  and records are in-memory only (daemon termination
  ends a running detached turn and drops uncollected
  records); one consumer at a time; the global permit
  and `Busy` admission are unchanged (no concurrent
  scheduling); uncollected records expire under the
  session TTL. No gevh integration was done.
- Not verified beyond CI: macOS/Windows black-box
  rests on CI run 49100733409 (12/12 at `f255934`);
  detached NEED rounds and the 300 s turn timeout
  under detachment were not separately probed.

Roadmap note recorded at this closure (Jojo,
2026-12-13): gevh integration is deferred until gevh
is ready; daemon development continues independently,
one milestone at a time. PG6 (daemon process
lifecycle management) is the next milestone, in its
own task.
