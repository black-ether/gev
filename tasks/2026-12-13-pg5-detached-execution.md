# PG5 — detached execution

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

Status: awaiting evaluation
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
