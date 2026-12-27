# SE3-D implementation plan — embedded recording

## Decision and scope

The accepted architecture and delivery order are **D1 → D2 → D3 → C** on the accepted
A/B contracts. The baseline is
`shell-execution` at `a7688de`, also the starting point of `feat/se3-d-recording`.
The [master plan, section D](SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md#d--recording-storage-and-degradation)
governs. The supplied full cross-platform pass is baseline evidence. All gates below are for
future implementation revisions. Names of new helpers and additive fields are proposals.

| Slice | Deliverable | Why this boundary |
|---|---|---|
| D1 | An embedded mode of `AiLogger`, private bootstrap, bounded producer encoding, ordered writer and close receipt | Every existing record can block. The privacy boundary and sidecar protocol must work before any caller can select this mode. Exercise directly in tests. |
| D2 | Session and worker evidence, shared terminal-result normalization, dispatch correlation, loss and replay rules | These depend on D1 admission results. Exercise with the embedded logger and controlled executors, preserving the old constructors and mock pins. |
| D3 | Resolve defaults, use the mode in embedded CLI asks and generation, connect private B3 finish, prove compatibility and failure isolation | Switch defaults only after both privacy and end-to-end isolation work. Exercise shell paths through the existing private composition. C owns production attachment. |

The [lifecycle evaluation](../tasks/archive/eval-se3-b-e1-lifecycle-1223-2320.md)
and [parallel evaluation](../tasks/archive/evl-se3-b-e1-1223-2310.md) require D to isolate
all logger I/O including drop, normalize transferred results, retain cross-Session fencing and
consume B3's structured health. Their Windows finding goes to C below. Keep the [A admission
invariants](SE3-A-IMPLEMENTATION-PLAN.md) and [B observation and retirement
contracts](SE3-B-IMPLEMENTATION-PLAN.md) throughout.

* One private owner, one pinned executor, A's atomic reserve and deposit accounting, B's exclusive
  Driver, epoch invalidation, watch and failure roots remain authoritative. No logger owns a
  worker, releases a barrier, acknowledges a token, retries dispatch or changes a host decision.
  Keep registry lock order and do no logging under registry, waiter slot or failure-index locks.
* Preserve capability authorization and freshness, direct dispatch, one admitted execution,
  the 16 SHELL attempts, four NEED rounds, must-answer rules and existing provider body. No
  approvals, new tool budget, execution loop, persistent progress, rendering or new IPC.
* Preserve `RequestFacts`, `session/observation.rs`, `Driver::drive_capturing` and ordered
  `Outcome` delivery with recording absent, healthy and degraded. Capture the committed answer
  before fallible delivery. Live observation never polls a log, waits for an acknowledgement,
  parses displayed commands or depends on log counters. CLI keeps the null progress sink.
* No new crate, storage service, spill, rotation, gevh importer or general migration of other
  hosts. No production shell, signal, environment or terminal work in D.

## D1 — One bounded writer inside ailog

### 1. Split storage from logical state

At baseline `ai/src/ailog.rs::Inner` holds a file, secrets, deduplication sets, aggregates and
metadata. `write_event` writes and flushes while locked. `write_payload` opens and truncates
under that lock. `Drop` calls `session_end`. In `client/transport.rs::run_request`, the provider
publishes timing, records its end, then posts Done/Error. `Session::cancel` can claim that same
end. Moving only shell ends off-thread leaves both paths vulnerable.

1. Keep the existing `create`, `create_with_id`, `bootstrap_logger` and public record APIs for
   synchronous hosts. Add an explicit embedded constructor/bootstrap and private storage variant
   in `ailog.rs`, with writer and native helpers under `ai/src/ailog/` as needed. Share event
   definitions, counters, scrub rules and naming. Select by executing host, never merely by
   capability or `--log`. Embedded mode has **no producer-side file**, even during error recovery.
2. Keep one `Arc<AiLogger>` per recorded Session. Session, request trace, committed worker and
   `ExecHandle` can retain producer references. Store the embedded `SecretSet` directly accessible
   without taking a file or queue lock. Preserve idle-only `Session::attach_logger`, merge and
   revision identity. Give the driving host a single-use close/acknowledgement handle independent
   of the number of producer references. Keep it through cancellation, transfer and final health.
3. Producer state owns logical claims, open/finalized turns, sums, execution admission facts and
   the sole FIFO sender. Use a short critical section for claims, tally, sequence assignment and
   `try_send`. Construct variable-size evidence outside it. No disk, channel wait, credential
   resolution, large copy, arbitrary callback or formatting of unbounded input in this section.
   Prepare competing request ends independently, then commit one winner under this lock.
   Keep logical success distinct from queue acceptance. Fixed-size aggregate/amendment fields
   may be encoded into reserved space at commit. Handle poison/encoding errors locally and
   disable recording if logical state is unsafe. No logging unwind into execution or custody.
4. Use one named, fallibly spawned std thread and one bounded FIFO per embedded recording.
   The writer owns the receiver, validated directory handles, events handle, at most one open
   sidecar and the current unit. It shares only credit accounting, bounded status/counters and
   one-shot readiness/completion signals. No back-reference to logger, secret set, Session,
   credential store, executor, worker handle, diagnostic stream or launch gate. No thread per
   event, retry thread, unbounded completion queue or sender cycle.

### 2. Start, stop and account for every owner

* Resolve intent and destination inputs without probing storage. Pass only bounded path inputs
  and the generated Session ID to the thread for absolute path handling, validation, creation
  and opening. Use a one-shot ready result after all private handles are verified. Propose
  **100 ms total readiness** from spawn attempt, measured separately from shutdown. A single
  atomic pending → accepted/abandoned handoff arbitrates the timeout race. On spawn failure,
  error, disconnect or timeout, close submission, abandon late readiness, skip the bootstrap
  producer and proceed unlogged. A returning late opener closes its own handles. Empty private
  remnants are possible. Never reopen or recursively clean a user path.
* After success only, run the existing host secret/metadata producer on the caller, register
  secrets, offer `session_start` first and attach before send. If the start cannot be admitted,
  disable this recording. On attach refusal close this unused recording, leave Session state
  intact and continue. Keep logging-only credential access distinct from preparation and
  Session's independent per-request key resolution. No key lookup for a failed open.
* Active → sealing is a single producer-state transition. Include all claims committed before
  the cutoff, flag outstanding starts/requests and unfinished work, reject further disk offers
  from surviving references. A producer still encoding at cutoff cannot append behind the
  footer. Track active encoders with a bounded counter under the same state transition.
  Mark unfinished submissions at seal, including those with no committed start yet.
  Move the sender to the sole closer under the lock, then release the lock before projecting
  any health rows. Offer final health then one `session_end`, drop the sender and let
  the receiver drain to disconnect. Do not require
  another queue slot to signal close. Preserve logical terminal handling after the cutoff.
* Writer completion means preceding accepted units processed, events flushed, handles released
  and a single status sent. Track success, degraded drain, failure/disconnect and timeout
  separately. No durability claim. Drop the thread handle without waiting, use the completion
  signal for bounded observation. Final logger/host drop requests closure at most once without
  waiting or doing I/O, including unwinding. Never require last-Arc destruction for explicit
  close. On timeout relinquish the receipt, never touch the files or restart. A blocked I/O
  thread may survive until process exit, losing the suffix. If it returns it finishes or
  fails closed and exits on its own.
* Bound stranded threads too. Use a single outstanding recording-writer permit for the
  one-shot embedded CLI process, released by thread exit including bootstrap failure. Reuse
  the same logger on reset. On an allowed Driver replacement seal the old recording, never
  reuse its identity or wait for its writer. If the permit is busy, degrade the new recording.
  Keep test permits per fixture. No global restriction on editor/daemon loggers or A/B reuse.

### 3. Queue ledger and memory proof

One unit is one JSONL event with its optional sidecar and the information needed to select
success or omission. A late amendment is a separate ordered event. Use a fixed-capacity
`sync_channel` with nonblocking sends and an independent checked credit ledger. A reservation
moves with the buffer through construction, queue and writer. A receive frees **no** credit.

| Charge | Units | Encoded capacity |
|---|---:|---:|
| All constructing + queued + in-flight units together | 64 | 4 MiB |
| Ordinary traffic within that total | ≤56 | ≤3 MiB |
| Capacity protected from ordinary traffic | 8 | 1 MiB |
| Within the protected capacity, keep for shutdown summary and session end until seal | 2 | 16 KiB |

* Classify session/turn boundaries, attempts, starts, ends, amendments and shutdown evidence
  as lifecycle. Requests, responses, retrievals and metadata use ordinary capacity. Lifecycle
  can borrow free ordinary capacity. Apply both class and total ceilings, capping **all**
  non-footer traffic at 62 units and 4 MiB minus 16 KiB. Bound each footer to 8 KiB.
  No priority reordering or eviction. Reservations improve availability without promising
  every row survives saturation.
* Before copying, count or conservatively size from borrowed inputs with checked arithmetic.
  Reserve a unit and bytes together using a short ledger operation. Never spin or wait for
  space. Use separate pre-reserved footer storage and credits inside the limits so that
  ordinary encoders cannot exhaust the closer's scratch or slots. Never acquire producer
  state from the ledger. Charge actual buffer capacity including LF, escaping, framing, generated names,
  both alternative fragments if retained, digest, numeric patches and unused capacity.
  Use fixed-size allocations or a capped writer, shrink the charge only after freeing storage.
  Never allocate then check. No writer-side reserialization into a second record buffer.
* Try an event with sidecar, then event alone with null reference and explicit omission.
  Keep large optional fields out of the reserve when reduced evidence suffices. Count a lost
  event if even the required evidence cannot fit. No unmarked clipping of a command. On
  oversize, allocation failure, stale revision, lost claim, failed send, disconnect, writer
  error or unwind, release exactly the reservations still owned. On success free the unit
  **after** its buffers are dropped following payload and line processing including flush.
  Fatal failure drops the receiver and queued units. A permanently stalled unit stays charged.
* Bound scratch separately. Proposed implementation uses a counting pass and a streaming
  encoder into the reserved buffer, fixed-depth JSON traversal and at most two 64 KiB
  temporary work areas per recording, claimed without waiting. Large strings stream through
  the encoder. Bound traversal work too, stopping on the input, depth or encoded ceiling
  before building a tree or retrying with a larger buffer. Use bounded immutable secret
  snapshots for recording, with a proposed 64 KiB total snapshot allowance including
  indices, sharing the current revision where possible.
  If that allowance is exceeded withhold sensitive recording, never truncate the secret set
  or change Session/collector protection. Limit writer scratch to 16 KiB outside charged
  data, bound bootstrap path storage by platform limits and measure thread stack separately.
  Prove actual bounds or revise the implementation before enabling defaults.
* Audit allocations **upstream** of `write_event`. Avoid logging-only full clones in
  `run_request`, cancellation, `request_start/end`, `turn_start`, metadata and retrieval.
  Borrow response fields and usage. For requests reuse the typed body from
  `client/protocol.rs::build_request_body` during wire serialization for the scrubbed
  projection. Keep one unchanged wire encoding and preserve exact bytes when clean. Never
  parse a huge wire body into a second unconstrained tree. Reject over-limit input before
  cloning, hashing or escaping. Cap retained metadata/dedup copies too.
* Bound embedded bookkeeping independently of queue length. Use fixed per-turn tables sized
  for the existing caps, including the exhaustion response and final redispatch (allow 24
  requests and 17 shell IDs per turn). Retain a bounded number of finalized turns for late
  claims, e.g. eight plus the active turn, with a monotonic closed watermark. On exhaustion
  degrade further recording before dropping required pending correlations or accepting a
  duplicate. Never constrain execution or grow a tombstone per event forever. Leave retained
  daemon sessions on their existing path. Report queue, scratch, state, thread and existing
  engine/collector memory separately. The 4 MiB figure covers encoded storage only.

### 4. Private storage, including concurrent readers

Keep `<root>/<YYYYMMDD-HHMMSS>-<session_id>/events.jsonl` and adjacent `payloads/`.
Accept a single safe generated ID component and generated plain filenames only. Resolve
relative destinations against the invoking cwd, retain the configured display label separately.
Reject ambiguous roots, traversal, unsafe components, aliases that bypass checks and unverifiable
filesystems. Preserve existing base permissions. Validate every existing component and hold
directory identity through child creation. A preflight canonicalization followed by reopening
a string path is racy.

* Unix — use existing `libc`, walk from a trusted open anchor with `openat`,
  `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, create missing base components with `mkdirat`,
  reopen and verify type, owner/access and identity. Allow a concurrent base creator only
  after validation. Require safe parents against substitution during mkdir/open, including
  sticky shared parents where applicable. Require fresh session and payload directories
  (0700), exclusive regular files (0600, `O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC`),
  verify with `fstat`. Never follow symlinks or relax a user's umask. Test macOS temp-path
  aliases using real physical fixture roots and explicit rejection cases.
* Windows — use the pinned `windows-sys` bindings and the descriptor construction pattern
  from `gevcard/winacl.rs`. Create each owned object with a protected current-user DACL,
  verify owner, access, type, identity, noninheritance and absence of reparse points by handle.
  Use a verified volume anchor and single-component handle-relative opens/creates
  (e.g. `NtCreateFile` with `RootDirectory`, open-reparse semantics, directory/non-directory
  constraints and `FILE_CREATE` for fresh children). Audit exact binding/features before use.
  Reject unsupported namespaces, device/stream names and junctions. Pin parents against
  substitution, allow readers of events and completed payloads. No create-then-repair interval.
  The credential helper's path-based checks and three-principal file policy alone do not
  establish this contract.
* `temp.rs::{create_dir_all_private,private_file_mode}` provide creation modes only.
  Never fall back to recursive append/truncate. Create descriptors private atomically,
  including during concurrent launches. Never hold `spawn_gate` across storage I/O.
  Fail closed on unsupported platforms or uncertain privacy. No helper process or package
  addition. Justify any narrow target feature delta against the native primitive it enables.

### 5. The submission boundary and publication protocol

1. Only a private, fully scrubbed encoded unit may enter the FIFO. Untrusted values include
   question, title, paths, prompts, provider fields, usage extensions, error/detail, command,
   response, reasoning, NEED and fetched text. Use longest-first nonempty-secret matching,
   structural string-value scrubbing for JSON, raw and escaped forms for text, and fail closed
   on malformed/unsafe payloads. Preserve schema keys, generated IDs, fixed enum tags, numbers,
   booleans and references. Omit unsafe dynamic keys/subtrees instead of leaking or corrupting
   them. Count replacements additively, preserve payload `redacted: true`. No headers, env map,
   raw panic, secret list, unsanitized fallback, raw output digest or temporary disk copy.
2. Snapshot the shared secrets and revision before projecting. Validate that revision again
   at producer commit, synchronized with registration through publication. Keep lock order
   producer state → brief revision guard, never hold secrets while encoding or doing I/O.
   If changed, rebuild once from complete inputs outside locks or omit unsafe evidence and
   count loss. A later registration cannot retroactively secure published bytes. Register
   the actual request key before its first evidence. If bootstrap cannot safely resolve a
   required scrub key, disable sensitive logging and leave send/refusal to Session.
3. Keep `payloads/t{turn}-r{request}-request.json`, the matching `-response.json` and
   `payloads/t{turn}-ret{retrieval}-result.txt`. Prepare safe reference/null alternatives at
   the producer. The writer exclusively creates, writes all bytes, flushes and closes the
   sidecar **before** selecting its reference in the event. Any failure selects null
   (`payload` or `response`), omits the digest, increments errors and records the reason.
   An unreferenced private partial file may remain. Never reuse it.
4. `request_start` currently computes `sha256_hex(body)` before scrubbing. For every
   embedded recording, including shell-off sessions, compute SHA-256 over the exact
   stored bytes when scrubbing changes a fingerprinted payload and label it
   `sha256_basis = "stored_payload"`. Preserve existing hashes for unchanged payloads
   and the healthy legacy shell-off field set. Preserve `bytes` as request size and
   distinguish stored size when different. Omit
   unavailable hashes. Audit `turn_effective_record`'s prompt hash as well, computing only
   from safe projection when sensitive. No hash of omitted or unsanitized sensitive evidence.
5. Write one UTF-8 object and LF in FIFO order. Flush each event for live visibility.
   Handle short writes by advancing only by bytes actually written. Treat zero progress,
   unrecoverable write error or failed event flush as terminal. Latch failure, stop appending,
   discard remaining units and signal failed completion. Never append a repair, close marker
   or new JSON after a possibly torn line. A writer panic disconnects the channel and
   releases credits. No synchronous retries, alternate sink or claim of persistence on enqueue.

### D1 completion gate

With SHELL both enabled and disabled, independently hash the referenced sidecar bytes.
For changed payloads verify the stored digest and basis and absence of the original digest.
For unchanged payloads compare against the existing hash and healthy legacy fields.
For omitted or failed payloads assert a null reference and no digest.

Use controllable storage operations inside ailog plus actual private roots. Gate each open,
write, flush and close with entered/release acknowledgements. Hold one dequeued unit, fill
ordinary slots and bytes independently to exact limits and one over, then lifecycle and footer
limits. Verify smaller fallback, checked overflow, failed/abandoned construction, queue
disconnect, queued drop, no premature credit return and zero after release. Measure high-water
capacities with simultaneous producers and worst escaping, oversized input, huge usage and
one-character secrets. Inspect queued units before releasing storage.

Force readiness timeout on either side of acceptance, spawn failure, create denial, collisions,
root swaps, symlinks/reparse points at each depth, unsafe ACL, hard-linked existing files,
short/zero writes, ENOSPC/quota, partial JSONL and failed flush. Check private permissions from
birth, existing base unchanged, no inheritance, no outside writes and simultaneous readers.
Assert one thread exit and handle/credit reclamation on every returning path. Bound permanent
stalls in watchdog subprocesses. Prove a stalled writer cannot block registration, a second
producer, cancellation, explicit close request or last drop. Stop before D2 on raw queued bytes,
unaccounted allocations, a broken reference, writer access to producer state or unbounded wait.

## D2 — Execution evidence at the accepted boundaries

### 1. Use the producers that exist after B

Keep the envelope `ts`, `session_id`, `kind`, numeric `turn_id`, current JSON names and
types. Extend embedded fields through private projections so users constructing the existing
public structs and the synchronous SE1 mock path remain compatible. Record timestamps at
production, never when the disk unblocks.

**Session owns turn and round identity.** Use `Session::request_origin` and the frozen
`RequestOrigin { session_id, turn, request }` from the committed turn and logical
`turn_request_seq` for request records, retrieval links and execution origins. Carry that
identity through redispatch, cancellation and transfer. Never derive it from logger counters,
enqueue success, persisted event counts or reader ordinals. A lost record leaves a gap.

**Every embedded recording tracks logical order**, including NEED-only, ordinary explicit
logging and generation. Advance `record_seq` from one exactly once per claimed logical event,
including projection/encoding losses, rejected offers and suppressed ends. Commit a failure
as a counted loss even if encoding produced no buffer. Duplicate claims and sidecar fallback
consume no additional sequence. Keep the counter internal on healthy legacy shell-off records.
Expose it on embedded SHELL records and report gaps on degradation as specified below.

| Producer | Required logical transition and persisted evidence |
|---|---|
| `Session::send → dispatch_with` | `session_start`, optional title `metadata_update`, `turn_start` with effective config, then `request_start` before the first provider worker. Record effective SHELL alongside NEED for SHELL turns. No turn on refusal or soft-cap warning. Use the Session origin even when a preceding record was lost. |
| `run_request`, `cancel`, reset/disconnect | Keep timing publication before trace and terminal send. Claim `request_end` once by (turn, request), preserving outcome, HTTP status, duration, TTFT, optional raw usage and response `content/reasoning/need/partial`. Distinguish cancellation's host timing from transport facts. A reset can precede a late worker end. Preserve a disconnect gap if no terminal trace exists. Never invent a successful response. |
| `finish_done → do_fetch` | A completed NEED response that really fetches gives a single `retrieval` linked by turn, completed `request_id` and per-turn `retrieval_id`, with lines, bytes, duration and optional result. Follow-up gets a new request number. The parsed response hint alone cannot establish execution. |
| `finish_shell_request`, `refuse_shell_attempt`, `start_execution` errors | Claim one `execution_attempt` with Session-local `execution_id`, `executed: false`, `refused` or `malformed`, safe reason and additive `origin_turn`, `origin_request`. No pair. Cover malformed/validation, no executor/scope, invalid cwd, live/retiring refusal, exhaustion, waiter arm and worker spawn failure. Never emit `denied`. |
| Successful worker entry in `Session::start_execution` | Keep `exec::write_execution_start` first, before gate, cancellation/rechecks and `execute`. Claim once. Persist execution ID, origin of the completed model request, additive `dispatch_id`, scrubbed verbatim command, dialect, executable, effective cwd, effective `timeout_s`, `timeout_clamped` and `process_started: false`. The 1,024/512-byte live description is unsuitable here. Budget for the 128 KiB source command including worst redaction/JSON expansion. |
| `poll_execution_result` **or** `exec/worker_custody.rs::run_waiter` | The sole join winner offers one `execution_end` with the same turn, execution, dispatch and origin, outcome, nullable exit/signal and safe detail, measured duration through inline cleanup, normalized evidence below and cleanup status. Include pre-execute cancellation, failed cwd/executable recheck, backend admission/spawn failure, timeout, disconnect recovery, panic and late transfer. No fabricated end at exit. |
| `turn_end`, `amend_fields`, seal | Preserve `answered`, `cap_stopped`, `error`, `cancelled`. Count each refusal/malformed once as an attempt, each start once as attempt and execution, duration once at end. Omit zero-activity shell fields. Late request, retrieval, attempt, start or end updates finalized state and appends `turn_amend` with existing reason and corrected cumulative totals. Amendments replace those totals, never add another round. |

The master table predates B's removal of pending decisions. Before dispatch, record an
identified SHELL proposal refused as stale/cancelled if such a transition actually occurs.
A stale ID, rejected send, failed freshness gate or cancellation before a completed proposal
has no new attempt. `cancel_execution` now signals only a matching live worker. A dispatch ID
minted before failed worker creation cannot establish dispatch or justify a start. A's
registry refusal **inside** execute belongs to the started pair. No new preflight admission.

### 2. Normalize once at either join site

1. Move the missing observation context from Session-only `exec_observation` into
   `ExecHandle` at successful dispatch. Carry origin request, dialect, effective cwd and a
   clone of the shared revisioned secret handle. Reuse turn, IDs, limits, collection revision,
   clamp, executor and optional logger already there. Never move the environment or full
   prepared request into the waiter. Preserve the handle-less compatibility cases explicitly.
2. Extract a common pure terminal projection from `poll_execution_result`,
   `apply_result_redaction`, `format_execution_observation` and `exec::write_execution_end`.
   Use it after `join_result` in both paths. Keep poll's `PollObligation`, recovery and
   acknowledgment, and waiter's `Claim`, summary, `state.observe`, proof and once-only
   publication. No I/O or wait for recording between join and publication. Only poll delivers
   `ExecutionCompleted`, inserts history and may redispatch. Late transfer can only record
   and settle. A retained/unjoinable handle remains B evidence.

   **B2 publication is unconditional after join and custody observation.** In
   `run_waiter` retain the terminal summary and proof independently of recording. Contain
   all recording-only work from projection through encoding and submission within a narrow
   fallible boundary outside the slot lock. Catch recording unwinds there. On failure mark
   loss best-effort without another fallible logging call. Every branch reaches the same
   B2 publication of proof, `Phase::Done` and `state.classify` exactly once. Never return
   early, unwind through `Claim`, or convert a recording fault into retained custody.
   Keep the offer before publication so finish can include available late evidence.
   Apply the same isolation to poll so recording cannot trip `PollObligation`.
3. Pin identity and clamp from the handle. Reuse `exec/collector.rs::normalize_excerpt`
   and Session revision checks, including a second normalization after redaction. Check
   reported truncation, omitted counts and actual oversize even for replacement executors.
   Scrub complete fields before escaping/clipping. With registered secrets, withhold unsafe
   truncated text without boundary attestation or on revision mismatch. Revalidate complete
   text with the latest set. Fail closed on unrepresentable or unsafe text, report omissions,
   retain numerical facts. Bound and sanitize failure details, cwd, marker/control escapes,
   cleanup errors and final assembled seams. Add event replacements to existing result
   redactions with checked/saturating accounting. `write_event` currently overwrites them.
4. Share one bounded model/log rendering even when logging is off. Reserve a bounded truthful
   summary, separators, drain warning and truncation/withholding notices first. Apply both
   **50 KiB and 2,000 lines** to the final decoded observation including framing. Split the
   remaining byte and line budgets 25% head / 75% tail on UTF-8 and whole escape boundaries.
   Count a final unterminated line. Re-scrub after SHELL escaping and joining. Recompute
   notices and recheck both bounds after expansion, falling back to a safe counted summary
   if necessary. Use bounded passes, never repeated whole-string growth. Apply the same
   final size check to refusal observations. Keep the existing 256 KiB cumulative insertion
   check and must-answer branch. No new read, output channel or model-visible log warning.
5. On the existing embedded end include `observation` and explicit withheld/truncated
   status. Keep `raw_bytes_observed`, `sanitised_bytes_produced`, `sanitised_lines_produced`,
   retained/omitted bytes and lines, `capture_status`, `redactions`, `cleanup` and
   `duration_ms`. Verify produced = retained + omitted in each sanitized unit. Separate
   presentation-only loss and final rendered bytes/lines from excerpt accounting. The
   `stream` object carries `complete`, `stop`, `eof_reached`, `drain_handed_bytes`,
   `drain_discarded_observed_bytes` and `unobserved_remaining_possible` when known.
   Missing stream facts remain unknown. Incomplete capture gives lower bounds. Never infer
   raw lines or conflate retention with drain, exit with cleanup, or subsequent registry
   recovery with the original result.

Keep stdin EOF, merged output, replacement decoding, streaming control sanitization,
`BoundedCollector::with_redaction`, longest-secret carry and coalesced snapshots ≤10 Hz.
Set embedded `artifact_status = "omitted_redaction_unavailable"`, no path or artifact
reference. Preserve mock `"none"`. Of the 8 MiB ceiling allocate **zero bytes per command
and zero aggregate across processes and sessions per root**. Measure events and existing
sidecars separately in E, including inline observations. No spool or raw output file.

### 3. Ordering and incomplete evidence

* Add a producer-side start claim beside `attempted_executions` and `ended_executions`.
  Track refused, start accepted, start lost and terminal claim by identity. Keep origin
  metadata even on admission loss. Logically count once regardless of writer success. A
  failed start offer suppresses its disk end and counts the suppression. An accepted start
  precedes its end on one FIFO. An event-file failure stops the suffix, so an unwritten
  start cannot leave a later persisted end. A dropped end leaves the start open.
* Normal order is completed request → attempt **or** start → end → any next request.
  An attempt has no end. A quick retirement can close the turn before a scheduled worker
  enters. Preserve actual order, including late start/amend and end/amend after turn end.
  Never delay cancellation for a start. A healthy reader must see a flushed start during a
  held command. No synchronous durability barrier before execution.
* Close the worker scheduling race explicitly. Capture the dispatch-to-origin association
  in bounded producer state before handing off the prepared request, provisional until
  worker entry or successful spawn return, whichever comes first. Roll it back on spawn
  error. Only worker entry claims the start. A committed worker still awaiting entry at
  seal contributes to unfinished work even if its first offer arrives after seal.
  This registration conveys no execution authority and never gates the spawn.
* Keep bounded counters by failure class and sticky `recording_incomplete`. On writable
  records distinguish `payload_status` values such as omitted-size, queue pressure, unsafe,
  or write failure from a naturally absent payload. Distinguish redacted, deliberately
  bounded/excluded evidence and actual recording loss. Missing spill by policy is normal.
  Carry cumulative loss on the next admitted event after a gap and in `session_end`,
  including dropped events, suppressed ends, omitted payloads, open requests/executions and
  failed shutdown-row offers. Preserve `log_errors`. On healthy shell-off records omit
  these new fields. On loss include the first affected sequence and cumulative counts even
  for shell-off sessions. The writer patches fixed-width or reserved
  numeric/boolean fragments in the footer with prior sidecar failures in FIFO order.
  A terminal write failure may leave only an earlier prefix and an out-of-band diagnostic.
* Read LF-complete records in file order. A sequence gap, missing counterpart, unsafe/null
  expected payload, missing footer or torn tail limits what can be inferred. A live open
  pair is pending. At finalization an unmatched start is interrupted/unknown. A cleanly
  written footer can close an incomplete recording. Neither a footer nor a shutdown row
  completes an execution. No inference from elapsed time, aggregate differences, answer
  text or queue acceptance. An acknowledgement timeout means **delivery unknown**. It
  cannot reliably be appended to the file that timed out.

### D2 completion gate

Extend `ai/src/ailog.rs`, `exec/collector.rs`, `exec/worker_custody.rs`, Session tests and
`ai/tests/se1_shell_*.rs`. Parse every line and referenced sidecar. Gate worker entry,
send-before-return, poll ownership, waiter claim/join/publication and seal. Force each winner
against cancel, reset, replacement and last drop, including the late start case. Count transfers,
joins, claims, actual writes, amendments and releases. Check repeated identical commands,
reserved turn gaps, same local ID in another Session, all refusal paths, rechecks, worker
and executor panic, redispatch refusal and a nonzero child followed by an answer. Compare
normal and transferred projections for identical inputs. No second end or late history.

Gate `run_waiter` at joined and publication. Inject a returned error and a caught unwind
separately at terminal projection, encoding and submission, plus full and disconnected
queues. For settled and unresolved fixtures, hold storage blocked and require publication
and waiter exit under watchdog before release. Compare against recording off. Assert one
join, exactly one proof publication, identical summary, watch classification, failure roots
and B3 health, with no duplicate end, false release or extra retention. Fail D2 if any
recording fault prevents publication.

Across all embedded modes force a lost logical event between two successful offers.
Inspect the internal sequence, first loss and next writable report, including shell-off
legacy field checks. Compare Session origins and live boundaries with recording off,
healthy and degraded across burned turn IDs, missing request records and redispatch.
Require identical turn/request identities and links for surviving evidence.

Split short, overlapping, JSON-sensitive and multibyte secrets at every chunk, UTF-8, ANSI,
escape, head/tail and notice boundary. Register during collection and between encoding and
commit. Test malformed JSON, text resembling JSON literals, forged counts, absent attestation,
newlines, invalid bytes, maximum framing and >8 MiB streams. Measure collector capacities,
redactor pending/carry and scratch beyond `peak_working_memory_bytes`. Cross complete/incomplete
drain with full/truncated retention. Verify canaries and positive replacement markers in
queued data, all files including partial ones, diagnostics and model observations. Inspect
outbound requests separately to prove logging never rewrites the wire. Force loss of each
side of every pair, an amendment and footer. Stop on false completion, orphan execution end,
unbounded output, secret exposure, log-dependent live facts or any change to A/B ownership.

## D3 — Policy, integration and process finish

### 1. Resolve the embedded invocation before creating Session

`ai/src/client/config.rs` preserves absent versus trimmed-empty `AiProviders.log_dir`.
`Capabilities::default()` is **NEED true, SHELL false**. Default logging requires effective
SHELL, so built-in and NEED-only asks default to off, including bare, file and piped asks.
An embedded ask with effective SHELL records even when no command executes. Use
`prepare_for_backend`'s resolved selection and `AiConfig.capabilities` after setup. At
`dispatch_after_prepare` / `dispatch_command_after_prepare` pass route and intent into
`ask.rs::run_turn` before `Driver::new`. Supply the same resolved inputs to private owner
tests before bind. Do not infer mode from an attached executor, document, terminal,
committed turn, provider count, model reply or actual tool use.

Expose the distinction already in `ailog::configured_log_dir_with` through a narrow pure
resolver. Keep the parsed leading flag as explicit enable or unspecified. Resolve nonblank
UTF-8 `GEV_AI_LOG_DIR` first, then trimmed TOML. Ignore blank/non-UTF-8 environment overrides.
Only unspecified falls through to `paths::sessions_dir_with` under the home directory,
independent of `GEV_CONFIG_DIR`. Apply the following matrix after destination precedence.

| Invocation | Absent destination | Nonempty destination | Explicit TOML blank with no winning override |
|---|---|---|---|
| Embedded ask with effective SHELL, any NEED setting | On at `~/.gev/sessions` | On there | Off |
| Embedded ask with SHELL false, any NEED setting | Off | Off | Off |
| Generation-only `gev -c`, any profile | Off | Off | Off |
| Leading `--log` on any of these | On at default | On there | Off with existing unresolved-directory warning |

An unavailable requested/default root degrades with a safe warning. A deliberate disable
without `--log` is silent. A destination alone never opts an ordinary ask or generation into
logging. No new flag. Off means no writer, lookup for logging, harness directory, output,
spool or persistent event. Pin all combinations including a nonempty environment over blank
config. Preserve `CliCommand` generation and prompt behavior.

### 2. Integrate both embedded paths without enabling shell

1. Keep daemon v8's serialized `session_driver::LogSetting::{Off,MissingDirectory,Directory}`
   and `LogSetting::resolve` semantics. `ask_with_prompt`'s daemon branch loads only the
   destination. `daemon.rs` resolves the client setting and the daemon owns configuration,
   `new_with_id/from_session`, retained/detached drives and release. No mode inference on the
   client or replacement of a retained logger. Keep `ai_log_ensure` in
   `tui/src/app/ai_panel/conversation.rs` on explicit destination, panel-open bootstrap,
   metadata/repository updates, secret registrations and reset behavior. Neither host gets
   shell or new defaults.
2. Use a private embedded recording context on the existing driver path. Keep shared
   `drive` wrappers and daemon event vocabulary. Factor only the bootstrap logic required
   from `ask.rs::attach_cli_logger` so both storage variants use the same key and
   `session_start_record` producer. Route embedded setup after preset cancellation check,
   before first `Session::send`. Skip the legacy attach branch even if embedded bootstrap
   failed. One attach per Session, no retry on soft-cap resend. Retain the host receipt outside
   fallible drive code. Preserve initial freshness checks and provide a final check after slow
   setup and before a cap retry using the existing `verify_fresh_before_dispatch` inputs.
   No stale send, alternate provider, or change to a committed capability snapshot.
3. Ordinary `run_turn` currently drives directly into `Output::finish`. It needs its own
   explicit recording close on success, refusal, timeout, failed delivery and unwind, without
   constructing `EmbeddedOwner`. Retire any active turn before sealing. Share the same
   finalization helper and deadline contract as private B3. Never wait for a provider worker
   merely to flush a log. Keep the ordinary answer, newline, failure status and command cleaner.
4. `Driver::drive_capturing` currently returns on a failed diagnostic emit and `Output::apply`
   calls `eprintln!`. Embedded logging warnings must bypass that failure path. Reuse B3's
   bounded diagnostic writer and private stderr duplicate. Make this facility available
   to ordinary embedded logging without requiring a platform executor. Submit a fixed safe
   cause once, preserving explicit warning wording where safe. Sample sticky writer status
   at existing driver boundaries and before closing diagnostics, so overflow and storage
   failures can be reported without writer callbacks. Never echo an unchecked path,
   secret or OS/panic text. A dropped warning cannot cancel a drive. Keep the urgent slot
   for custody. C retains the full embedded diagnostic and panic-hook migration.
5. Audit help, sample config and the research-log invariant at implementation time. Explain
   the effective-SHELL default, data retained (including prompts, document context and responses),
   destination, disable and generation behavior. Do not advertise shell enablement.

### 3. Project the actual B3 decision

In `cli/src/embedded/finish.rs::EmbeddedOwner::finish`, preserve the original answer status,
retire once and retain the single monotonic **3 s** custody budget. Keep delegated shutdown,
direct fallback only on definite nondelegation, no retry on unwind, final hold/reports/failures
then pending-before-resource scan, sticky Outstanding and `Health::clean` unchanged. Keep
the owner and retiring Driver alive through the final snapshot. Replacement still requires
exclusive host control, no hold/failure, zero publishers and no charged row. Logging cannot
grant reuse or block retirement.

After reconciliation project the same `Health` that becomes `Completion.health` and the same
`original` into bounded typed inputs to `AiLogger::execution_shutdown`. Keep CLI-private
types in CLI. No stderr parsing or second registry scan. Freeze ordinary offers at the
cutoff, including all available late ends/amendments. For every non-clean exit do the following.

* Iterate `health.rows` in its existing map order once. Offer one bounded
  `execution_shutdown` record with `scope = "row"` per key, independently of stderr's
  eight-row/4 KiB cap. Include ordinal, session envelope, dispatch and execution IDs, token
  kind and value. Distinguish reportless `None`, synthetic `Some(0)` and real tokens.
  Preserve distinct keys even for the same dispatch. Include returned/session source flags,
  hold stage, worker stage/reason, in-flight and safe terminal facts from `ExecutorFailure`,
  phase, attempts, age_ms, leader exit known, nullable live members, unreclaimed, owner,
  operation/panic, charged, evicted, acquisition unknown and allowlisted last error when known.
  Preserve conflicting source identities and uncertainty. Use fixed semantic fields, bounded
  scrubbed text and explicit unknowns. No raw error, path, command, PID guess or environment.
* Take origin from a matching `ExecutionHold.origin` or the dispatch-to-origin mapping
  retained at worker commitment. Verify identity including session before associating. Use
  null origin when absent/foreign. Session-local execution numbers alone cannot join rows
  across replacement. Keep original Outstanding membership and updated resource facts even
  after recovery. Pending-only, accounting fault or uncertain delegation may have **zero**
  rows. Never invent a token or execution to fill the gap.
* Offer a final `execution_shutdown` with `scope = "summary"`, `original_status`,
  `exit_status = 3`, decision (drained/outstanding/unknown), pending state/count or
  accounting fault, uncertainty, row total, admitted and omitted counts. Count attempted
  rows independently of stderr and distinguish offered from written. A readable summary
  follows all accepted rows. On full queue continue bounded per-row accounting and mark
  incomplete. No unbounded batch or blocking to guarantee every row on a failed sink.
  Clean exit needs no shutdown rows. End both paths with the once-only `session_end`.

Split `embedded/diagnostics.rs::Diagnostics::finish` into final submission/normal channel
close and receipt wait. Open **one** `FlushWindow(Instant::now())` for final I/O after
custody reconciliation. Start both closes before waiting on either. Pass only
`window.remaining()` to each wait, including zero, and check ready receipts without blocking
at expiry. Record diagnostic and logger acknowledgements separately from `Completion.flush`.
Two stalls consume **at most 100 ms of requested acknowledgement waits in total**, never
100 ms per sink. Preserve the existing diagnostic result meaning. No join, fallback write
or extension on interrupt. Keep `Completion::deliver` once, priority 3 > 130 > 1 > 0,
including a successful answer with exit 3 and a nonzero child with exit 0. Measure readiness,
registry, retirement, final waits and wall time separately. Short state locks, scheduling,
OS calls, credential/provider work and blocked answer stdout are outside explicit wait bounds.

## Cross-repository compatibility contract

Read-only comparison against sibling `gevh` HEAD
`69f12c31f74ab54e2369391adb82c8cfb1651252`. Paths in this section are relative to
that repository unless marked gev. The existing adapter can continue ingesting ordinary
records. **It cannot currently interpret D's execution or degradation semantics.** With the
following native identities and loss rules a future adapter can join observed lifecycles
without guessing. Missing evidence remains unknown.

### Agreement, conflicts and authoritative facts

| Concept | What gevh does today | What gev must preserve or supply |
|---|---|---|
| Recording and identity | `src/session/{mod,model,gev}.rs` accepts nonempty string or numeric IDs, rejects a foreign session, scopes activity hashes by source, session, thread, turn, kind and native key, falling back to line when absent. Equal content digests can belong to distinct occurrences. | Keep the logger's Session ID and numeric turn. The daemon's `<session>/<n>` labels the same pair. Reserved numbers can be burned. Neither gevh workspace IDs, activity hashes, line numbers, daemon frame sequence nor timestamps identify requests. No new global ID scheme. |
| Turn and round | `projection.rs` and `hierarchy.rs` group by native turn, treat each Model activity as a round and number rounds across the session in activity order. A turn can span many rounds. `answered/error/cancelled` map to completed/failed/interrupted. `cap_stopped` falls through terminal default completion. | One committed user send is one turn. One logical `dispatch_with` is a round even for discarded responses. Pair `request_start/end` by (session, turn, request), restarting request numbers at 1 each turn. Never persist a viewer round ordinal as request ID. Preserve cap stopping separately from failure, cancellation, final text, command exit and host status. |
| Response and timing | `gev::read` projects request messages and assistant content from sidecars, imports partial and usage, and leaves missing counterparts as gaps at finish. `semantic.rs::timing` can derive bounds from a matching request timestamp pair and reads duration/TTFT. | Transport timing precedes tracing and differs from poll elapsed and observation timestamps. Preserve nullable TTFT, duration source on host-claimed partial ends and available partial usage. Keep `RequestEndKind` snapshots independent. A provider completion can race host cancellation. A trace winner is not a claim the host displayed or accepted an answer. |
| NEED | `gev::read` creates a Retrieval linked by `RequestedBy` to the requesting model. Missing/unresolved links are gaps. | `DiscardedNeed` then `Fetched` follows synchronous fetch. Persist the actual retrieval and requesting ID. `RetainedNeed`, must-answer, disabled syntax or a response-side `need` hint do not prove a retrieval. No invented pre-fetch callback. |
| SHELL and tools | `projection::is_execution` counts Tool and Retrieval. Native Command can be a child of a tool. `group.rs`, `operations.rs` and `semantic/tools.rs` can reconstruct wrapper operations, poll links, timing or command status for richer sources. The gev adapter has **no** such shell reduction. | One completed proposal maps to one refused attempt or one dispatched pair. Join to its producer by `origin_turn/origin_request`. Use (session, execution ID) for the attempt or pair, check turn and dispatch on both ends. `DispatchId` is process-wide, `ExecutionId` Session-local, `CustodyId` registry-local. None is a PID, provider call ID, gevh shell tab or cross-process key. Do not count attempt + start, infer acquisition or invent wrapper commands. |
| History, result consumption and steering | The gev adapter ingests complete request snapshots. `projection.rs` recognizes retained history by role/content, falls back to a qualifying user input for the request and distinguishes recorded, inferred and ambiguous consumption. `observe` retains selected fields, not all raw properties. | `turn_start.question` is authoritative. User-role messages can be fetched context, shell observations or must-answer instructions. Equal repeated strings, a following request or assistant text cannot prove human steering, final disposition or which result was sent. B exposes `AnswerDisposition` live. Resume/send opens a new turn. No in-turn steering exists. |

The producer of a tool and the recipient of its result are separate relationships. D supplies
the former explicitly, plus direct bounded end evidence even without redispatch. For embedded
SHELL turns, add an optional typed link on the **actual next** `request_start` when dispatching
a just-inserted result. Carry source turn/request, execution or retrieval ID and the new
message index from history insertion. Distinguish refusal feedback, output, fetched input and
must-answer instruction. Clear on failed dispatch, reset or retirement. No consumer link on
late ends, omission from history or unsent requests. This proves inclusion in the constructed
request only. Test repeated identical observations and failed send. Keep it local to recording
and out of provider messages. General history provenance, exact steering, distinguishing every
assistant disposition offline and synthetic tool hierarchies remain future integration.
A missing link in legacy, shell-off or degraded captures cannot authorize a guess.

For a concrete replay test, let turn 7 request 1 produce retrieval 1 and request 2 dispatch
execution 4 with dispatch 19, then cancel turn 7. A late end for 4/19 belongs to request 2.
Its amendment corrects turn 7 totals. There is no consuming request for that result. After
proven retirement, turn 9 request 1 is a distinct round. In the unresolved variant, a
shutdown row for dispatch 19 explains ownership only. If the end was lost, the aggregate
duration cannot establish the outcome. A new Session's execution 4 must remain separate.

### Usage is per logical model request

* gev `client/protocol.rs::Usage::from_provider` exposes optional prompt/completion and cost,
  plus the raw provider object. `RequestFacts` can hold usage even on error or cancellation.
  `ailog::UsageSums` takes prompt/completion before input/output aliases, nested cached
  tokens then cache-read/cached aliases, cache-creation and cache-write aliases, nested then
  flat reasoning, and cost. It emits only observed component sums and no grand token total.
* gevh `semantic.rs::tokens` prefers input/output to prompt/completion, checks
  `cached_input_tokens`, `cached_tokens`, then nested cached tokens, uses
  `cache_write_input_tokens`, and prefers `reasoning_output_tokens` then `reasoning_tokens`
  then nested reasoning. It reads `total_tokens` directly. `hierarchy.rs::summarize_usage`
  counts each round once, tracks missing rounds and partial fields, and treats absent
  input/output/total as partial. It does not reduce gev cost or consume gev aggregate aliases
  as additional requests. Alias conflicts or incomplete provider fields can yield different
  displays even for intact logs.
* D preserves scrubbed provider `request_end.usage` or null, including discarded rounds,
  extensions, reported zero, cache, reasoning and cost. No guessed totals, double counting
  of subsets, retries, amendments or summary rows. Preserve existing aliases and aggregate
  meanings. Flag loss of oversized/unsafe usage. Protect sum arithmetic from overflow and
  mark unavailable/incomplete rather than wrapping or panicking. Future readers can reconcile
  alias preference and coverage explicitly. No provider wire change or token estimator.
  Test absent, zero, partial, conflicting aliases, extreme values and a late correction.

### Incremental and degraded ingestion

* `gev::recordings` discovers nonempty session files one directory below the root.
  A gevh-injected `GEV_AI_LOG_DIR` supplies a destination under the same precedence rules.
  Preserve title/repository updates as metadata. `Ingestor::feed/record/finish` buffers
  incomplete lines, including split UTF-8. Static finish also parses an unterminated tail.
  `live.rs::Stream::batch` checks file identity, shrinkage and offsets in up to 65,536-byte
  reads. Keep the file append-only and visible, complete lines LF-terminated, no rewrite,
  rename, rotation or dependence on a single read per event.
* `gev::sidecar/pending` accepts plain names under adjacent `payloads/`, checks supplied
  SHA-256 against actual bytes and parses JSON except retrieval text. Live mode defers
  unavailable/mismatched references up to three seconds or final drain. Direct ingestion
  has no such wait. The current pre-scrub digest can cause a healthy redacted body to be
  discarded. D1's stored-byte basis and null-on-failure prevent that stall. Keep
  `redacted` meaningful. An omitted response must never masquerade as empty model output.
* `gev::read` diagnoses unknown kinds, including `turn_amend`, `execution_*` and shutdown,
  while `mod.rs` retains raw rows. The old adapter neither links those events nor interprets
  loss counters. `gev::ended` requires `session_end` on the last raw row.
  `src/app/workspace.rs` drains and checks for a partial tail and malformed records.
  Unknown-kind diagnostics alone do not disconnect. The reader may say “Session ended”
  despite logical gaps. Preserve the footer as the last row. Treat recorded loss separately
  from transport termination, surface it in gev now and defer gevh presentation to its owner.
* A future adapter should reduce D's native links and amendments, retain unresolved or
  contradictory rows as gaps, and keep open commands pending until a real end or final
  unknown. It cannot recover omitted content, absent terminal usage or the cause of a torn
  suffix. D supplies no fake terminal result, durable receipt, progress feed or common crate.

**Compatibility gate in gev.** Generate and parse synthetic direct, NEED, shell, mixed,
cancelled, amended, unresolved and saturated recordings. Replay at every byte boundary on
small fixtures and across multi-read lines, with a held writer, temporary EOF, bad digest,
null/missing payload, unknown additive kind, foreign session, missing pair member and torn
tail. Compare complete-prefix identities, links, gaps and usage with single-pass results.
Independently verify named files and stored digests at first line visibility. Assert no
post-footer byte. Use local format assertions, with no gevh dependency, changes or claim of
current shell playback support.

## D3 completion and release gate for C

1. **Policy and compatibility.** Extend `cli/src/tests.rs` credential-count tests to both
   bootstraps. In `cli/tests/cli_ask.rs::a_default_ask_writes_no_log_files` and
   `cli_pipes.rs::a_document_ask_writes_no_log_files_without_the_log_flag`, move the
   negative assertions for the built-in NEED-only profile, and cover both-false and
   effective-SHELL profiles.
   Preserve explicit blank plus `--log` warning. Cover `cli_command`, setup, delegation,
   files, stdin, profile changes and cap retry. Inspect the log before releasing a gated
   first response, even with no tools. Keep `daemon_reuses_gev_with_identical_snapshot_requests_and_logs`
   comparing healthy shell-off events after existing volatile-field normalization. Keep
   daemon retained identities, detached replay, Finished/Released order, editor panel
   bootstrap/metadata and `se1_shell_off_logs_keep_the_pre_se1_shape` pinned.
2. **Real composition.** `cli/tests/se3_embedded.rs` includes private modules and stubs
   `attach_cli_logger`. The `logger` case in `tests/support/se3_cases.rs` supplies only
   `MissingDirectory`. Share the real embedded bootstrap and close path with this harness,
   retain the negative case and add actual private directories, native held commands and
   controlled writer faults. Do not expose production launch switches. Prove start visibility
   before worker release and a single execution marker with and without logging.
3. **Isolation matrix.** For identical scripted provider and executor inputs compare off,
   healthy, creation/attach refusal, oversized payload, queue saturation, sidecar failure,
   torn event, flush failure and permanent stalls at readiness, request, start, cancel,
   transfer, end and footer. Use per-instance gates and bounded watchdog subprocesses,
   never sleep to establish ordering. Check request bodies, B boundaries/usage and outcome
   order, stdout exactly once, exit precedence, refusal/launch counts, cancel signal,
   independent cleanup, charges, publisher count, failure-store lifetime and no abandonment.
   Require progress **before** releasing the stalled writer. Check resource baselines after
   release and no aggregate spill under concurrent CLI processes sharing a root.
4. **Health and time.** Compare serialized rows to the actual structured map with >8 rows,
   repeated local IDs, synthetic zero and real tokens, tokenless failures, late publication,
   recovered Outstanding, pending-only, fault and uncertain shutdown. Compare clean, full,
   closed and stalled stderr crossed with healthy and stalled logs. Force both receipt orders,
   zero remaining, one sink consuming the full allowance and a late worker after seal.
   Use fake time for exact budgets and watchdogs for real pipes/files. Assert one shutdown,
   preservation of answers and command evidence, no lost status 3 and bounded final drop.
5. **Revision evidence.** Run affected tests per slice, then locked all-target suites for
   `ai/Cargo.toml`, `cli/Cargo.toml` and `tui/Cargo.toml` (e.g.
   `cargo test --locked --manifest-path ai/Cargo.toml --all-targets`), production builds
   without test-support and `scripts/check-windows-launchers.py` with its positive control.
   Use isolated roots, blocking HTTP fixtures and normal parallelism. Repeat native privacy,
   inheritance, admission and finish checks on Linux, Windows and both macOS architectures.
   Account for exact revisions and unrun legs. Stop on any A/B regression, synchronous
   embedded storage access, leak, unsupported success claim, missing failure evidence on a
   writable sink, consumer break or result dependent on recording. Full candidate CI,
   real-provider smoke and repeated maximum-turn disk growth are E evidence.

## Accepted decisions and handoff

* The owner approved D1's stored-payload SHA-256 rule for changed embedded payloads,
  including shell-off sessions. Unchanged hashes and healthy legacy fields stay compatible.
  D2 requires logical sequencing in every embedded recording, Session-native turn and round
  identities, and unconditional B2 terminal custody publication through recording failures.
  Keep all disabled paths empty and synchronous daemon/editor behavior unchanged.
* The readiness limit, scratch/table bounds, two protected footer slots and optional
  next-request link are proposed implementation choices to validate at the gates.
  No owner change to the master queue totals, logging policy, custody or exit rules is needed.
  Full evidence under unbounded storage failure is impossible within those limits.
* **C owns Windows inherited environment preparation.** Both evaluations saw a fixture
  problem with unfiltered `vars_os()`. A controlled environment removed the failure. The
  exact offending entry was never captured. The mechanism is confirmed by
  `ai/src/exec/windows/transport/encoding.rs::validate_prepared_env`. Per-drive names
  such as `=C:` contain a forbidden equals sign. `Session` consumes host `ExecScope.env`
  through `build_child_environment`, which does not remove all invalid names. Before
  attachment C must filter per-drive entries, handle empty names, NUL, invalid UTF-16 and
  case-insensitive collisions, preserve intended development state and credential exclusions
  last, keep native rejection fail-closed and add a native inherited-entry fixture. No
  environment capture, preparation or validator change in D.
* C also owns the production owner outside fallible drive, no retry after Unix bind failure,
  full freshness recheck and interrupt sampling around setup/send/retry/poll, pausing the
  cumulative 300 s non-execution wait, terminal restoration, panic-safe diagnostics and
  answer/status/help integration. E repeats the native deadline and unresolved-exit matrix
  on the enablement candidate. No new dependency on recording for future live observation.
