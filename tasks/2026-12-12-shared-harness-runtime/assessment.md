# Shared gev harness runtime — boundary assessment

Standalone investigation report for task `shared-harness-runtime`
(R1). Baseline: `cli-daemon-g1` at `df78400`, the accepted CLI
daemon G1 tree. No production code was modified. Primary sources:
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
   work rather than moving it; behavior changes only in which
   process resolves, with the invariants re-proved.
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
| Context assembly | Host acquires the document and chooses policy inputs; gev-ai owns the policy builders and protocol core | Daemon mode keeps assembly client-side for now: the snapshot and the rrg outline exist only there. The interface passes the assembled first message and the document as data, as the v1 protocol already does. |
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
- question and the host-assembled first message;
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

**Proposal: the daemon is the sole resolver in daemon mode.**
- The client sends selection names, question, assembled
  message, target, document, and log setting — no resolved
  config, no fingerprints of config. It needs only the config
  *path* (to derive the endpoint key), which `ai/src/paths.rs`
  gives it without parsing anything.
- The daemon resolves at dispatch from the current files —
  strictly fresher than any client resolution — and applies the
  same checks it already applies: checked aistate load,
  selection block, keyless-only. It reports the resolved
  provider/model back in its first event, so the client's
  `asking …` line names what will actually be used.
- **Invariants preserved or strengthened:** the freshness
  gate's purpose — never send on a config that changed since
  resolution — is served better, because resolution and
  dispatch become one step in one process; the residual
  resolve-to-dispatch race Hana noted shrinks to the daemon's
  own load-to-send window, the same class as embedded. The
  selection block and the no-silent-substitution rule are
  enforced server-side today and stay there. Nothing about
  embedded mode changes: its client-side gate remains, because
  there resolution and dispatch are already one process.

**Proxy duplication: keep the check, move it to admission.**
The proxy fingerprint exists because the daemon's environment,
not the client's, decides the route ureq takes — a real
invariant (Hana reproduced refusals for daemon-only,
client-only, and `NO_PROXY`-only differences, with zero
provider requests). The duplication to remove is not the
comparison but its placement: today the document crosses
before the refusal. Move it into the handshake — the daemon
sends its proxy fingerprint with `Admission::Ready` (extended
with the fingerprint), the client compares against its own
and disconnects before sending the request frame on mismatch.
Same invariant, earlier refusal, nothing sensitive crosses
(fingerprints only, as today), and the document never leaves
the client for a turn that will be refused. The config
fingerprint disappears entirely under sole resolution; the
proxy fingerprint remains because two environments genuinely
exist.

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
adapter feature:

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

1. **Delayed cancellation / worker draining.** A cancelled
   turn's slot is held until the HTTP worker exits, bounded
   only by ureq's 600 s global timeout, while the client hears
   about the cancellation promptly. The harness interface must
   therefore model completion in two phases — *consumer
   completion* (`Finished`) and *execution release* (worker
   joined, log finalized, slot freed) — as distinct, named
   states, not as one event doing double duty. Any
   persistent-session design inherits this per session: a
   draining worker blocks its own session's next turn; whether
   it blocks other sessions is an admission-policy decision
   the design must state, not discover. The 600 s bound should
   be documented where the protocol is documented, and a
   receive timeout considered, before anything relies on
   prompt slot recovery (Hana's wording, adopted here).
2. **`Finished` semantics.** `Finished` means the event stream
   is complete; it does *not* mean the log is finalized —
   today, next-ask admission is the barrier that guarantees
   finalization. The shared interface must state this in its
   contract: either `Finished` carries an explicit
   log-finalized indicator, or the admission guarantee is
   written down as the protocol's rule. For persistent
   sessions the distinction multiplies: per-turn `Finished`
   vs session close are different events and need different
   names.
3. **Session identity correlation.** Today two ids are minted
   per daemon turn: `EventSequence` generates one
   (`daemon.rs`, via `ailog::new_session_id`) for the event
   envelope, and `AiLogger::create` independently generates
   the log's session id (`ai/src/ailog.rs`). The client
   validates the envelope id's consistency but cannot
   correlate a stream with its log by identity — only by
   timing. Unify: mint once, pass the same id to the logger
   and the envelope. This is a prerequisite for persistent
   sessions (resume-by-id must find its log) and for gevh
   (any third consumer will correlate streams, logs, and
   support requests by this id).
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

- **Different change classes.** Consolidation (§2 items 1–2,
  §5, §7 item 3) is behavior-preserving: its evidence is
  byte-equivalence of provider requests, log sequences, and
  stdout/stderr, and it can be reverted without protocol or
  contract consequences. Persistent sessions change the wire
  protocol, the daemon's state model, and surface a new CLI
  opt-in against a standing statelessness contract — a public
  contract change, which triggers evaluation and a human
  decision on the contract wording itself.
- **Dependency, not identity.** Persistent sessions depend on
  the unified session identity (§7.3) and benefit from sole
  resolution (§5), but neither depends on persistence. Doing
  consolidation first shrinks the persistent-session group to
  its actual novelty: retention, resume frames, TTL, and
  per-session drain policy.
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

- **PG1 — Shared harness pieces (consolidation).** Logger
  bootstrap helper and outcome-disposition reducer in gev-ai;
  CLI, daemon, and editor adopt them. No loop, no gate move,
  no protocol change. Done when: the fixture harness
  (`scripts/measure-cli-daemon.py`) shows identical provider
  request bytes, log event sequences, and stdout/stderr across
  embedded / daemon-cold / daemon-warm, before and after; the
  editor's drain, cancel, NEED, and A8i tests pass unchanged;
  per-package counts decomposed; closure diff shows no new
  crate in gev-ai or gev-cli. Evaluation: yes (send path).
- **PG2 — Daemon sole resolution and admission handshake.**
  Daemon mode only: client stops resolving config (paths +
  selection names only); daemon resolves at dispatch and
  reports the resolved provider/model in its first event;
  proxy fingerprint moves to the admission frame and refusal
  happens before the request frame is sent; the request
  carries the host system prompt as a field. Done when:
  Hana's refusal probe set (wrong config state, blocked,
  keyless violation, proxy mismatches) still produces zero
  provider requests, now with the document provably unsent on
  proxy refusal; request-byte and log equivalence holds for
  successful turns; embedded mode untouched. Evaluation: yes
  (credentials-adjacent boundary, public protocol).
- **PG3 — One session identity, named completion semantics.**
  Mint the session id once; the logger and the event envelope
  share it; document `Finished` vs execution release (and the
  600 s drain bound) in the protocol's documentation; align
  the daemon's refusal/lock messages noted by Hana if the
  serve path is touched anyway. Done when: a black-box probe
  correlates a daemon turn's event-stream id with its log
  file's session id; cancellation probes reproduce Hana's log
  sequence with `session_end` last and exactly once.
  Evaluation: yes (identity is the persistent-session
  prerequisite).
- **PG4 — Persistent daemon sessions (separate task, after
  PG2–PG3).** Session retention keyed by the unified id, TTL
  and explicit close, resume frames in a versioned protocol
  bump, per-session drain policy stated in the design, CLI
  opt-in only (`--session`), default one-shot path byte-for-
  byte unchanged. Done when: sequential invocations resume a
  conversation with isolated history per session; expiry and
  close are probe-verified; a draining worker's effect on its
  own and other sessions matches the stated policy; embedded
  behavior and the stateless default are regression-pinned.
  Evaluation: yes (public contract change), plus Jojo's
  decision on the statelessness-contract wording before the
  group starts.

Explicitly not proposed: a new runtime crate (the shared
pieces fit in gev-ai beside `Session`; a fifth package buys
symmetry at the price of the full per-package apparatus),
editor migration to the daemon, gevh integration, scheduling,
and sub-agent orchestration — all out of R1's scope.
