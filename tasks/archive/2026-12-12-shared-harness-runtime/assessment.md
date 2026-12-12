# Shared gev harness runtime — boundary assessment

Standalone investigation report for task `shared-harness-runtime`
(R1, amended by R2 on 2026-12-12: PG2's ownership and
behavior-change framing, PG3's identity/state model, and the
future-plan split between persistent conversations and
connection-independent execution). Baseline: `cli-daemon-g1` at
`df78400`, the accepted CLI daemon G1 tree. No production code
was modified. Primary sources:
`ai/src/session.rs`, `ai/src/retrieval.rs`, `ai/src/context.rs`,
`ai/src/client.rs`, `ai/src/ailog.rs`, `cli/src/main.rs`,
`cli/src/session_driver.rs`, `cli/src/daemon.rs` (+ `daemon/`
adapters), `tui/src/ai.rs`, `tui/src/app/ai_panel.rs`, and Hana's
G1 evaluation (`tasks/archive/2026-12-12-cli-daemon/evaluation.md`,
evaluated revision `4dc9661`, CI run 48934790243, 12/12).

Terminology: the **harness** is everything that runs one AI turn
around `gev-ai::Session` — preparation, dispatch, event
consumption, cancellation, logging. An **execution adapter** is a
way of running that harness: embedded (in the host process) or
daemon (in the resident `gev --serve-ai` process).

## 1. Harness responsibilities still owned separately

Already shared in gev-ai (not re-litigated here): the Session
lifecycle and NEED loop, retrieval resolution, context policy
builders and protocol core, provider config model and resolution,
key resolution and the credential store contract, the pure
`freshness_change` comparison, the transport worker, and the
logging mechanism. The hosts and the daemon separately own:

**CLI (`cli/src/main.rs`, `cli/src/session_driver.rs`)**
- Routing, prompts, first-run setup, provider selection inputs
  (`prepare_for_backend`, `resolve_selection`).
- Document acquisition: the `--file` snapshot with rrg hash
  verification, piped stdin, context-policy assembly of the first
  message (`Turn::first_message`).
- The freshness gate call (`verify_fresh_before_dispatch`) and
  its wording; refusal wording (`refusal_text`).
- Logger bootstrap (`attach_cli_logger`): log-dir resolution,
  secret registration, the `session_start` payload.
- The one-shot driver loop: 300 s deadline, `cancelled()` probe,
  cap-warning re-send, and `Output`, the stdout-answer-only
  accumulator. This driver is shared by the CLI's two modes only.

**Daemon (`cli/src/daemon.rs`)**
- Transport and framing (length-prefixed JSON v1, native
  adapters), endpoint identity from the config root, peer checks.
- Admission: a single global execution slot (`Permit`), busy
  refusal, a 5 s read timeout for holders that never submit.
- A second, server-side resolution of the provider config
  (`resolve`): reloads `ai.toml` and the checked aistate slice,
  re-runs `resolve_selection`, re-checks the selection block,
  keyless-only admission, and both fingerprint comparisons.
- Cancellation channel: a watcher thread where any byte or EOF
  cancels; after an interrupted turn it emits `Finished`
  promptly, then holds the slot until `wait_for_worker()`
  returns and the driver drops.
- Event enveloping: `EventSequence` mints a session id and
  numbers the driver's events (`SessionEvent`).

**Editor (`tui/src/app/ai_panel.rs`, via `tui/src/ai.rs`)**
- Its own send wrapper, drain (`poll_ai_events` /
  `ai_apply_outcome`), freshness gate call, logger bootstrap
  (`ai_log_ensure`), and refusal wording — the same choreography
  as the CLI driver's, with panel effectors.
- Message assembly from the live target/view, the live
  unsaved-buffer `HostDocument`, multi-turn history, and the
  A8i proposal path. These are host duties, not duplication.

**gevh**: no in-tree surface. It appears only as the named
future interface in the cli-daemon task records. Anything the
common interface hard-codes from the CLI — the `LogSetting`
shape, the blank CLI system prompt the daemon server hard-uses
(`CLI_SYSTEM_PROMPT` in `serve_client`), one-shot-only framing —
is a debt gevh would inherit.

## 2. What can be consolidated without changing behavior

Consolidation candidates, in order of safety:

1. **Logger bootstrap.** One gev-ai helper performing create →
   register secrets → `session_start` → attach, with the host
   supplying its `session_start` fields and secret list as data.
   Replaces `attach_cli_logger` (CLI/daemon) and `ai_log_ensure`
   (editor). Behavior identical; field payloads stay host data.
2. **Outcome-disposition reducer.** One pure reducer over
   gev-ai's `Outcome` (accumulate deltas; Final commits;
   DiscardedNeed discards; notices aside; TurnEnded closes).
   The CLI's `Output` becomes a printer over it; the editor
   derives commit/discard/notice decisions from it and keeps its
   transcript bookkeeping. This is the disposition table Hana's
   and the CLI's tests both pin, implemented twice today.
3. **Daemon-side sole resolution** (see §5): removes duplicated
   work rather than moving it. It is *not* behavior-preserving:
   it changes the refusal contract's shape (§5), and it requires
   policy-dependent message assembly to move with resolution
   (§5.1). It is listed here as consolidatable work, under its
   own group (PG2), not under PG1.
4. **One session identity** (see §7): mint the session id once
   and use it for both the event envelope and the log. This is a
   correlation fix, invisible in normal output.

Not candidates: the driver loop itself (the editor's cadence is
its event loop; it cannot adopt a blocking poll loop), refusal
wording (the remedies offered are host-specific on purpose),
message assembly (document provenance differs deliberately:
read-once snapshot vs live buffer), and provider management UI.

## 3. Ownership conclusions

| Responsibility | Owner | Notes |
|---|---|---|
| Context assembly | Host owns document *acquisition*; the executing runtime owns policy-dependent *assembly*, using gev-ai's policy builders under the config it resolved | Amended by R2 (§5.1): the client cannot both stop resolving config and keep calling `Turn::first_message(cfg.context_policy)`. Acquisition (snapshot, rrg outline, rendered outline/view text, name, language) stays host-side; choosing and applying the context policy moves to the process that resolved it. |
| NEED retrieval | gev-ai (session loop + `retrieval::fetch`) | Hosts supply `HostDocument` only. Daemon serves fetches from the shipped snapshot; editor from the live buffer. The trait is the boundary; it must stay per-poll, not snapshot-only, so the editor fits the same interface. |
| Provider configuration | gev-ai owns the model, resolution, and freshness comparison; hosts own selection inputs and management | In daemon mode the daemon should become the sole resolver at dispatch (§5). `gev model` and the editor's provider UI remain local host duties and never cross IPC. |
| Session lifecycle | gev-ai `Session` owns the turn lifecycle; the adapter owns session creation, retention, and destruction | Today the CLI driver creates one Session per invocation and the daemon one per connection. Retention (persistent sessions) is an adapter-level registry keyed by the unified session id — not a Session change (§6). |
| Cancellation | gev-ai owns the primitive (per-request flag) and the history/log claim semantics; adapters own triggers, deadlines, and drain policy | Triggers legitimately differ: editor Esc, CLI driver deadline (300 s), daemon transport byte/EOF. What must be common is the two-phase completion model in §7, not the trigger. |
| Execution events | gev-ai's `Outcome` is the canonical vocabulary; the envelope (session id + sequence) belongs to the shared harness layer | The daemon's `SessionEvent` is the only enveloped form today; embedded CLI events carry no identity or sequence. One envelope type for both adapters is the interface (§4). |

## 4. Minimum common interface for embedded and daemon execution

Expressed in the types that already exist; no new crate, and the
only new shared code lives in gev-ai beside `Session`:

**Input (per turn), all plain data:**
- selection: provider and model *names* (never a resolved
  config, never credential material);
- question, plus the document-acquisition outputs the runtime
  needs to assemble the first message itself (§5.1): document
  name, language, rendered outline/view text, and target —
  the host does *not* send a pre-assembled first message in
  daemon mode, because assembly depends on the resolved
  context policy;
- `TargetInfo` (ranges + breadcrumb) for the log;
- the document as `HostDocument` data (lines + flat
  `SectionEntry`s) for snapshot hosts, or a per-poll
  `&dyn HostDocument` for live hosts;
- the host's system prompt (today the daemon server hard-uses
  the CLI's blank prompt — a request field is required before
  any non-CLI host can use the daemon);
- a log setting (directory + enablement), resolved by the
  executing process.

**Output:** an ordered stream of enveloped events —
`{session_id, sequence, Event}` where `Event` is the driver's
existing vocabulary with gev-ai's `Outcome` inside — ending in
exactly one `Finished`. The session id is constant per session,
the sequence strictly increasing, and the id is *the same id*
the logger writes (§7).

**Refusals:** typed, before dispatch, with zero provider
requests: the existing classes (selection blocked, keyless-only
in daemon mode, config/proxy mismatch while §5's transition
lasts, busy). Adapters must not collapse them into one error
string; the daemon already keeps them distinct and the client
already validates the envelope strictly.

**Cancellation:** a probe/byte the adapter supplies; the
interface distinguishes *turn completion for the consumer*
(events may end, `Finished` may be sent) from *execution
release* (worker exited, log finalized, slot free). See §7.

Embedded execution is this interface with the transport removed:
the CLI driver already produces exactly this stream in-process
except for the envelope. Daemon execution adds framing,
admission, and the drain rule. The editor can adopt the input
shape and the envelope without adopting the driver loop.

## 5. Eliminating client-side configuration and proxy duplication

**Current state (daemon mode resolves three times).** The
client (1) fully resolves the config in `prepare_for_backend`,
(2) re-resolves it in the freshness gate
`verify_fresh_before_dispatch`, then (3) the daemon re-resolves
from its own config root in `resolve` and compares SHA-256
fingerprints of the config (8 fields) and of the proxy
environment (8 variables). Only fingerprints cross IPC, never
values — but the client's two resolutions exist solely to
compute a fingerprint and to print the `asking …` line, and the
question plus the full document snapshot cross *before* the
daemon's refusal can happen.

**Proposal: the daemon is the sole configuration authority
in daemon mode — which is not the same as a freshness
guarantee, and PG2 is not behavior-preserving.**
- The client sends selection names, question, the document
  acquisition outputs (§5.1), target, document, and log
  setting — no resolved config, no config fingerprint. It
  needs only the config *path* (to derive the endpoint key),
  which `ai/src/paths.rs` gives it without parsing anything.
- The daemon resolves from the current files and applies the
  checks it already applies: checked aistate load, selection
  block, keyless-only. It reports the resolved provider/model
  back in its first event, so the client's `asking …` line
  names what will actually be used.

**Sole authority vs freshness — the distinction R2 requires.**
Today's daemon-mode refusal contract has two different
guarantees braided together, and PG2 changes one of them:

- *Dispatch-time freshness* — the config used is the config on
  disk at the moment of dispatch, not a stale copy. Under sole
  authority this guarantee is *strengthened*: resolution and
  dispatch become one step in one process, and the residual
  resolve-to-dispatch race Hana noted shrinks to the daemon's
  own load-to-send window, the same class as embedded mode.
- *Agreement with the invoking client's resolution* — today
  the fingerprint comparison refuses when the daemon would
  serve anything other than what this invocation resolved and
  displayed. Under sole authority there is no client
  resolution to agree with, so this refusal *ceases to exist*
  in its current form. What replaces it: the daemon is the
  authority, it resolves at dispatch, and it reports the
  resolved provider/model before the turn proceeds. The
  selection block and the no-silent-substitution rule are
  unaffected — both are enforced server-side today — but the
  contract change is real: a config edited between daemon
  start and invocation is silently *adopted* (it is the
  current config) rather than refused as a mismatch, and the
  user's notice of what is being used comes from the daemon's
  report, not their own resolution.

PG2 must therefore be proposed, evaluated, and accepted as a
behavior-changing group with this contract change stated in
its done-when — not folded into behavior-preserving
consolidation. Nothing about embedded mode changes: there,
resolution and dispatch are already one process, and the
client-side freshness gate remains exactly as it is.

### 5.1 Message assembly moves with resolution (R2 point 1)

PG2 as originally sketched contained an ownership
contradiction: the client constructs the first message via
`Turn::first_message(cfg.context_policy)`
(`cli/src/main.rs`), and `SnapshotDoc::context_message`
applies the resolved config's context policy through gev-ai's
builders. A client that no longer resolves configuration has
no policy to assemble with. The resolution:

- **Document acquisition stays host-owned.** Reading the
  file, running rrg over the snapshot, verifying its hash,
  detecting the language, rendering the outline and view text
  — all of this is about the user's document, needs no
  configuration, and stays in the host.
- **Policy-dependent assembly moves to the executing
  runtime.** The daemon (and, symmetrically, the embedded
  driver) takes the question plus the acquisition outputs —
  document name, language, rendered outline/view text,
  header, target — and calls the same gev-ai context builders
  (`context_message` / `folded_context_message` /
  `view_context_message`) under the policy from the config it
  resolved. The builders are already shared gev-ai code; only
  their caller changes.
- **The shipped document payload grows, honestly.** The v1
  daemon `Document` carries only lines and flat sections —
  not the name, language, header, or rendered view/outline
  text that `SnapshotDoc::context_message` consumes. Those
  fields must cross as plain data. Rendering them is not
  policy work (the renderers are deterministic text builders
  over the acquired document); *choosing* among Full / Folded
  / View and applying the choice is the policy step, and that
  is what moves.
- Equivalence is checkable: for a fixed document and each of
  the three policies, the runtime-assembled first message
  must be byte-identical to today's client-assembled one —
  the fixture harness already fingerprints provider request
  bodies across all three policies, so PG2's done-when can
  pin exactly this.

**Proxy: admission comparison added, server-side enforcement
retained (R2 point 3).**
The proxy fingerprint exists because the daemon's environment,
not the client's, decides the route ureq takes — a real
invariant (Hana reproduced refusals for daemon-only,
client-only, and `NO_PROXY`-only differences, with zero
provider requests). Moving the comparison into the handshake
— the daemon sends its proxy fingerprint with
`Admission::Ready`, the client compares against its own and
disconnects before sending the request frame on mismatch —
makes refusal earlier and keeps the document from crossing
for a refused turn. It does **not** replace server-side
enforcement: the daemon still computes its own fingerprint
and refuses at dispatch, because the admission comparison is
performed by the client, and a client that skips or forges it
must not be able to make the daemon send through an
environment the invoking user never had. And it does not
eliminate the user's environment-alignment requirement: the
daemon and the invocation must still run under the same proxy
environment for a turn to proceed — admission only makes the
inevitable refusal cheaper and earlier. The config
fingerprint disappears under sole authority (§5); the proxy
fingerprint remains in both places because two environments
genuinely exist.

**What not to do:** do not send proxy *values* or the resolved
config over IPC to "share" the work — proxy URLs can embed
credentials, and a resolved config invites the client and
daemon to disagree about which copy is authoritative. The
duplication is removed by removing a resolver, not by copying
its outputs.

## 6. Stateless one-shot CLI with eventual persistent sessions

The CLI's statelessness is a contract, and the default path
must not change: an invocation with no session reference
creates an ephemeral session, runs one turn, and ends it at
`Finished` — exactly today's behavior in both adapters.

`Session` itself is already multi-turn (the editor proves it);
nothing in gev-ai needs to change. Persistence is a daemon
adapter feature.

**Two distinct capabilities, kept distinct (R2 point 5).**
"Persistent sessions" names two different things, and the
future plan treats them as separate capabilities with
separate groups:

- **Persistent conversations** — the daemon retains a
  session's history and logger across turns and across
  client invocations, so a later invocation can continue the
  conversation. The *turns* are still connection-bound: a
  turn runs while its client is connected, and a disconnect
  cancels it, exactly as today. This is PG4.
- **Execution independent of client connection lifetime** —
  a turn, once dispatched, runs to completion even if its
  client disconnects, and its events/result can be retrieved
  afterwards by reattaching with the session and turn ids.
  This changes cancellation semantics (disconnect no longer
  means cancel; cancel becomes an explicit operation),
  event retention, and result delivery. It is a different
  capability from conversation persistence, it is what
  interactive steering and any future detached/scheduled use
  actually need, and it depends on PG3's identity and
  completion model. This is PG5, a separate group in the
  same future task family — not a rider on PG4.

Neither capability changes the default: both are opt-in,
per-session properties, and an invocation that asks for
neither gets today's ephemeral, connection-bound turn.

- The daemon retains a `Session` (with its logger) keyed by
  the unified session id after `Finished`, with an idle TTL
  and an explicit close; a follow-up request names the session
  id and sends only the new question and a fresh document
  snapshot (documents are per-turn data, never retained state).
- One in-flight turn per session; the global single execution
  slot stays for the first persistent group — per-session
  concurrency is a later, separately measured question.
- The CLI surfaces persistence only as an explicit opt-in
  (e.g. a `--session <id>` flag; the daemon-issued id is
  printed to stderr, never stdout, preserving the
  answer-only contract). No invocation silently resumes
  anything; there is no "last session" implicit state.
- The log model already fits: one log session, many turns —
  the editor's in-process logs have this shape today. The
  daemon's per-connection log becomes per-session when the
  session persists.
- Editor and gevh adoption are out of scope for the group
  that introduces this; the protocol gains the frames
  (create/resume/close by id) in a versioned way, and v1
  one-shot clients keep working against a persistent-capable
  daemon.

## 7. Hana's G1 evaluation findings as design constraints

1. **Delayed cancellation / worker draining — a prerequisite
   to fix, not a bound to document (R2 point 4).** A cancelled
   turn's slot is held until the HTTP worker exits, bounded
   only by ureq's 600 s global timeout, while the client hears
   about the cancellation promptly. Documenting that bound is
   not a resolution. Interactive steering — a user or a gevh
   frontend cancelling and immediately continuing — needs
   *responsive* cancellation: after a cancel, execution
   release must follow within a short, named bound, which
   means the transport needs a receive timeout (or an
   equivalent worker-abort mechanism) well under the global
   timeout, so a silently held stream cannot occupy the slot
   for 600 s. PG3 therefore includes the responsiveness work
   itself, with a measured drain-latency criterion, as a
   prerequisite for interactive steering — not as a
   documentation item. Any persistent-session design inherits
   this per session: a draining worker blocks its own
   session's next turn; whether it blocks other sessions is
   an admission-policy decision the design must state, not
   discover.
2. **Identity and completion model — five distinct things
   (R2 point 4).** PG3 must distinguish, name, and state the
   observability of:
   - **Session identity** — one id per session, minted once,
     shared by the event envelope and the log (today two ids
     are minted per daemon turn: `EventSequence` generates
     one in `daemon.rs` via `ailog::new_session_id`, and
     `AiLogger::create` independently generates the log's —
     so a stream cannot be correlated with its log by
     identity, only by timing).
   - **Turn identity** — one id per turn within a session.
     Today there is none: events carry only session id +
     sequence, which is sufficient for one-shot turns and
     insufficient for persistent or detached execution, where
     a consumer must name *which turn* it is cancelling,
     awaiting, or reattaching to.
   - **Consumer completion** — the consumer has received the
     turn's full event stream (`Finished` today). It says
     nothing about the worker, the log, or the slot.
   - **Execution release** — the worker has exited, the log
     is finalized (`session_end` written, or `turn_end` for a
     retained session), and the execution slot is free. Today
     this is observable only indirectly: next-ask admission
     is the barrier that guarantees it.
   - **Session closure** — the session is ended and retained
     state discarded. For one-shot turns it coincides with
     execution release; for persistent sessions it is a
     separate, later event (explicit close or TTL expiry).

   Observability, to be documented in PG3's protocol text:
   session and turn identity are observable by every event
   consumer and in the log; consumer completion is observable
   by the connected consumer only; execution release must
   become observable (an explicit signal or a queryable
   state), not merely inferable from the next admission;
   session closure is observable by the session's owner and
   in the log. A consumer that cannot observe execution
   release cannot steer interactively — this is the concrete
   link between this item and item 1.
4. **Carried as deferred, not blocking:** refusal cosmetics
   (the client's `asking …` line precedes a daemon refusal —
   sole resolution in §5 removes the cause, since the daemon
   becomes the one that knows), the reused lock message in the
   second-daemon error, and the accept-loop / thread-spawn /
   panic robustness notes. These belong to whichever group
   next touches the daemon's serve path; they are not reasons
   to widen any group below.

## 8. Grouping decision: separate groups

**Runtime consolidation and persistent session lifecycle are
separate implementation groups — in fact, separate tasks.**
Reasons:

- **Different change classes.** PG1's consolidation (§2
  items 1–2) is behavior-preserving: its evidence is
  byte-equivalence of provider requests, log sequences, and
  stdout/stderr, and it can be reverted without protocol or
  contract consequences. PG2 (sole authority, §5) is a
  separate, explicitly behavior-changing group. Persistent
  sessions change the wire protocol, the daemon's state
  model, and surface a new CLI opt-in against a standing
  statelessness contract — a public contract change, which
  triggers evaluation and a human decision on the contract
  wording itself.
- **Dependency, not identity.** Persistent conversations
  depend on PG3's unified identity/completion model and
  benefit from sole authority (§5), but neither depends on
  persistence. Doing the earlier groups first shrinks the
  persistent-conversation group to its actual novelty:
  retention, resume frames, TTL, and per-session drain
  policy. Connection-independent execution (PG5) depends on
  PG4's retention and PG3's turn identity, and is separate
  again (§6).
- **Evaluation surface.** Consolidation is judged against the
  existing fixture harness and Hana's probe set. Persistent
  sessions need new probes (resume correctness, TTL expiry,
  cross-session isolation, drain-while-persistent) and a
  fresh CI-verified revision. Bundling them would make a
  failure in the novel half block acceptance of the
  behavior-preserving half.

## 9. Proposed implementation groups

For future tasks; nothing here is authorized by this
assessment. Each group is one Flowork group in its own task
(or a phase in one larger task, if Jojo prefers), with
evaluation triggered where noted.

- **PG1 — Shared harness pieces (consolidation).**
  Behavior-preserving and narrowly scoped, unchanged by the
  R2 amendment: logger bootstrap helper and
  outcome-disposition reducer in gev-ai; CLI, daemon, and
  editor adopt them. No loop, no gate move, no protocol
  change, no assembly move. Done when: the fixture harness
  (`scripts/measure-cli-daemon.py`) shows identical provider
  request bytes, log event sequences, and stdout/stderr across
  embedded / daemon-cold / daemon-warm, before and after; the
  editor's drain, cancel, NEED, and A8i tests pass unchanged;
  per-package counts decomposed; closure diff shows no new
  crate in gev-ai or gev-cli. Evaluation: yes (send path).
- **PG2 — Daemon sole configuration authority, runtime
  message assembly, admission handshake.** Behavior-changing;
  not part of PG1's equivalence claim. Daemon mode only: the
  client stops resolving config (paths + selection names
  only) *and* stops assembling the first message; it sends
  the question and the document acquisition outputs, and the
  daemon assembles the first message with gev-ai's builders
  under its resolved context policy (§5.1). The daemon
  resolves at dispatch and reports the resolved provider/
  model in its first event. The contract change in §5 —
  agreement-with-client-resolution refusals cease; dispatch-
  time freshness and the block/no-substitution rules stand —
  is stated in the group's done-when and requires Jojo's
  acceptance as a contract change. The proxy fingerprint is
  added to the admission frame for early refusal *and*
  retained as a server-side dispatch check (§5); the user's
  environment-alignment requirement is unchanged. The request
  carries the host system prompt as a field. Done when: for
  each context policy, the daemon-assembled first message and
  the provider request bytes are byte-identical to today's
  client-assembled ones (fixture harness, all three
  policies); Hana's refusal probe set (blocked, keyless
  violation, proxy mismatches) still produces zero provider
  requests, with the document provably unsent on an admission
  proxy refusal and a forged/skipped admission comparison
  still refused server-side; embedded mode untouched.
  Evaluation: yes (credentials-adjacent boundary, public
  protocol, contract change).
- **PG3 — Identity, completion states, and responsive
  cancellation.** Implement the §7.2 model: one session id
  minted once and shared by envelope and log; a turn id in
  the envelope; consumer completion, execution release, and
  session closure as distinct named states with their
  observability documented in the protocol text (execution
  release explicitly observable, not admission-inferred);
  and the cancellation-responsiveness work — a transport
  receive timeout or equivalent worker-abort so execution
  release follows a cancel within a short named bound,
  replacing reliance on the 600 s global timeout. Done when:
  a black-box probe correlates a daemon turn's event-stream
  session id with its log's session id and names its turn id;
  cancellation probes reproduce Hana's log sequence with
  `session_end` last and exactly once; a held-open-stream
  cancellation probe measures execution release within the
  group's stated bound (not 600 s); the daemon's refusal/lock
  messages noted by Hana are aligned while the serve path is
  open. Evaluation: yes (identity and completion semantics
  are the persistent-session and steering prerequisites).
- **PG4 — Persistent daemon conversations (separate task,
  after PG2–PG3).** Conversation persistence only (§6):
  session retention keyed by the unified id, TTL and explicit
  close, resume frames in a versioned protocol bump,
  per-session drain policy stated in the design, CLI opt-in
  only (`--session`), default one-shot path byte-for-byte
  unchanged. Turns remain connection-bound: a disconnect
  cancels the in-flight turn, as today. Done when: sequential
  invocations resume a conversation with isolated history per
  session; expiry and close are probe-verified; a draining
  worker's effect on its own and other sessions matches the
  stated policy; embedded behavior and the stateless default
  are regression-pinned. Evaluation: yes (public contract
  change), plus Jojo's decision on the statelessness-contract
  wording before the group starts.
- **PG5 — Execution independent of client connection
  (separate group, after PG4).** Detached execution only
  (§6): a dispatched turn survives client disconnect;
  cancellation becomes an explicit operation by session +
  turn id instead of a transport side effect; events are
  retained for reattachment and later result retrieval. Done
  when: a probe disconnects mid-turn, the turn completes,
  and a reattaching client receives the full ordered event
  stream and the same final answer the log records; an
  explicit cancel by turn id stops a detached turn with
  PG3's release bound; connection-bound turns (PG4 and the
  one-shot default) are provably unaffected. Evaluation:
  yes (cancellation semantics and public protocol).

Explicitly not proposed: a new runtime crate (the shared
pieces fit in gev-ai beside `Session`; a fifth package buys
symmetry at the price of the full per-package apparatus),
editor migration to the daemon, gevh integration, scheduling,
and sub-agent orchestration — all out of R1's scope.

## 10. Constraint recorded at acceptance (2026-12-12)

Recorded by Jojo when accepting this assessment, for future
orchestration work — not implemented by any group proposed
here, and PG1 is not to be expanded to accommodate it:

**Session ownership and information visibility are
distinct.** A model operating within one session may
eventually observe, delegate to, or control other sessions
through the runtime. The design must therefore preserve
independent session logs while allowing future cross-session
event references and runtime-level coordination records.
Ownership of a session (whose it is, who may drive it) must
not be conflated with visibility (which sessions' events a
given session or consumer may see or reference).
