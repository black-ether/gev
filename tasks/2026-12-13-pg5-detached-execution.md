# PG5 — detached execution

Status: in progress (contracts established; implementation
not yet started)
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

- [ ] A turn dispatched with detachment selected runs
      to completion even if its client disconnects
      (assessment §9: the probe).
- [ ] Cancellation of a detached turn is an explicit
      operation naming its turn id, with PG3's
      release guarantee and bound.
- [ ] A client can reattach to an active or completed
      detached execution and receive the full ordered
      event stream and the same final answer the log
      records.
- [ ] Missed events are recoverable: reattachment can
      resume from a named sequence position.
- [ ] One-shot and PG4 connection-bound behavior is
      preserved by default (no detachment selected →
      no change; harness equivalence holds).
- [ ] PG1–PG4 guarantees preserved: answer-only
      stdout, identity, freshness, provider refusal
      honesty, PG3 release semantics, PG4 retention
      semantics.
- [ ] No concurrent execution scheduling, no
      sub-agent orchestration, no gevh integration.
- [ ] Each acceptance criterion is verified with
      implementation locations and evidence in the
      close-out; the task stops at awaiting-evaluation.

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
