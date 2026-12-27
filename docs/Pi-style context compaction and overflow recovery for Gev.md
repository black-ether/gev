 Research report: Pi-style context compaction and overflow recovery for Gev

 Revisions inspected (research only; no repository files changed):
 - Gev: feat/agent-cli-usability at 1e83c746036c2e75d522bc474a98afd0460031a1
 - Pi: earendil-works/pi at cd9c7cd4bcb93a318d99a7d6e2ccc9cea3aac6c7 (2026-12-25)

 1. Pi source findings

 ### 1.1 Live token accounting and missing usage

 - Pi anchors context size on the last applicable non-aborted, non-error assistant usage with non-zero
   calculateContextTokens, not on message estimates alone:
     - totalTokens || input + output + cacheRead + cacheWrite
     - then adds estimateTokens() for messages after that assistant.
     - packages/coding-agent/src/core/compaction/compaction.ts:140-223
 - It skips aborted/error/all-zero usage (:148-160), and returns a pure message estimate when no valid
   usage exists (:194-210).
 - Usage is invalidated when the projected prefix changed after the response—e.g. a later compaction or
   context_edit—by comparing the usage-owning entry against the latest invalidating entry
   (estimateProjectedContextTokens, :226-262). It also has timestamp checks for stale pre-compaction
   usage (agent-session.ts:3233-3250, :3333-3352).
 - Token estimates include text, tool-call names/arguments, tool results, system content/tool state,
   and reasoning blocks in the compaction estimator, using a conservative chars/4 heuristic
   (compaction.ts:276-350). The separate pi-ai estimator uses chars/3.5 and is used to clamp output
   room, including a 4k/15% safety margin (packages/ai/src/utils/estimate.ts:15-68,
   api/simple-options.ts:15-35).
 - contextWindow <= 0 disables proactive threshold compaction (agent-session.ts:882-890). After a
   compaction without a post-compaction assistant response, getContextUsage() deliberately reports
   tokens as unknown instead of trusting pre-compaction usage (:4511-4553).
 - Model limits come from Pi’s model catalog/registry (Model.contextWindow, Model.maxTokens), with
   per-model compaction overrides resolved through settings (settings-manager.ts:890-919).

 ### 1.2 Cut point, retained tail, and tool-call integrity

 - Threshold: contextTokens > contextWindow - reserveTokens (compaction.ts:264-270).
 - Defaults: reserveTokens = 16384, keepRecentTokens = 20000 (:120-130). Defaults and overrides can be
   model-specific.
 - findCutPoint walks backwards through the current projection accumulating message estimates until
   keepRecentTokens is reached, then chooses the nearest valid cut point at or after that entry
   (:432-503).
 - Valid cut points are user/assistant/bash/custom/summary entries; tool-result entries are never cut
   points (:353-408). Cutting at an assistant with tool calls retains that assistant and its following
   tool results. If trailing tool results alone exceed the budget, Pi falls back to the preceding
   assistant call rather than cutting between calls and results (compaction.ts:475-479; regression
   compaction.test.ts:394-428).
 - If the cut falls inside a user-message span, Pi records a split turn: older spans are summarized
   normally, the earlier part of the split span is summarized separately with a turn-prefix prompt, and
   the pieces are merged into one summary (:892-901, :978-1042, :1064-1105).
 - Repeated compactions start after the previous compaction boundary and can re-summarize previously
   retained messages when the recent window moves past them, passing the previous summary as iterative
   context (:861-925; tests compaction.test.ts:540-581). If the last entry is already a compaction, or
   no context-visible messages would be summarized, preparation returns None.

 ### 1.3 Summary generation, persistence, and history integrity

 - Pi serializes conversation to text: user and assistant text, assistant tool calls, and tool results
   truncated to 2,000 characters; reasoning/thinking is omitted (compaction/utils.ts:94-155). The
   summary request is a standalone tool-free request with its own system prompt and one user message,
   uses the same model, captures usage, disables cache writes, retries transient transport failures,
   and rejects error, length-truncated, or tool-calling summaries (compaction.ts:509-755).
 - Summary results are appended as a CompactionEntry with summary, firstKeptEntryId, tokensBefore,
   usage, details, fromHook, and a current system-message snapshot (session-manager.ts:91-104,
   :1304-1330). Session files are append-only JSONL (:1202-1220); raw earlier entries are never
   deleted.
 - Projection uses only the latest compaction summary plus entries from firstKeptEntryId through the
   compaction point and all later entries (session-manager.ts:468-514, :545-576). Older compaction
   entries inside a retained raw range contribute no second summary (:559-568). The summary becomes a
   synthetic user-role message wrapped in fixed tags (messages.ts:11-17, :185-192).
 - Raw history remains available for exports, stats, search, and billing; only model projection
   changes. context_edit entries allow append-only omission/replacement of projected content without
   deleting raw entries (session-manager.ts:167-180, :521-543).

 ### 1.4 Overflow, early length stop, omission, retry ordering, cancellation

 - Pi classifies overflow from three sources (packages/ai/src/utils/overflow.ts):
     1. Error text/status patterns, including token-window messages, provider 413/request-size errors,
        and provider-specific formats, excluding rate-limit/throttling matches (:40-181).
     2. Silent successful overflow: stopReason === "stop" with usage.input + cacheRead > contextWindow.
     3. Length-stop overflow: stopReason === "length", zero output, and input filling at least 99% of
        the window.
 - Separately, isRecoverableLength treats stopReason === "length" with output below the original
   desired max output as recoverable (:183-191). A length stop that reached the desired output limit is
   not recovered (tests packages/ai/test/overflow.test.ts:221-263).
 - Recovery behavior (agent-session.ts:3206-3360, :3372-3519):
     - Explicit overflow error or recoverable length: persist the final failed attempt, run
       turn/agent-end lifecycle, append context_edit omissions (replacement: null) for the failed
       assistant and all correlated tool results, compact, then retry via agent.continue() as a fresh
       run. The retry is routed with the failed response as failed context (:470-474, :1360-1392,
       :2143-2178). It performs at most one compact-and-retry per failure; a second failure reports
       failure instead of compacting again (:3294-3314).
     - Successful response that exceeded the window: compact but do not retry/continue the completed
       response (:3286-3292).
     - Threshold overflow after a completed response: compact without retry (:3324-3359).
 - Omission keeps the raw entries but excludes the assistant and matching tool results together from
   projected context. Matching is by tool-call IDs found in the projected context so resumed sessions
   and context edits cannot leave an unpaired tool result (:1360-1392; regression
   11227-recovery-omits-tool-results.test.ts).
 - If recovery compaction fails or is cancelled, Pi keeps the omission edits, appends no compaction,
   and schedules no retry; queued work follows ordinary rules (agent-session.ts:3487-3518;
   docs/compaction.md “Overflow and Length Recovery Ordering”).
 - _overflowRecoveryAttempted is reset on a new user message and on a successful assistant stop reason
   other than error/length (agent-session.ts:1238-1239, :1290-1295). Ordinary retryable errors
   (429/5xx/transient drops) use a separate backoff retry path and are explicitly not classified as
   overflow (:3992-3996, :4045-4085). Manual compaction aborts the run first and never retries
   (:3031-3188).
 - Cancellation aborts summary auth/request and retry backoff; no partial summary is persisted
   (:3023-3196, :4029-4092; tests 9340-9777-auto-compaction-cancellation.test.ts,
   7048-compaction-truncated-summary.test.ts).

 ### 1.5 Edge behavior in Pi

 - Large tool results: tools are expected to truncate results before history (Pi’s read/bash tools do).
   Compaction summary serialization further truncates each tool result for the summary prompt.
   Compaction itself does not split or truncate a retained tool result.
 - Single oversized message/spike: if the oversized item is the only/current retained context, there
   may be nothing eligible to summarize; preparation returns None, and recovery cannot shrink it. Pi
   does not silently truncate arbitrary messages.
 - Repeated compactions: only the latest checkpoint applies; older summarized entries stay raw but
   contribute nothing. Re-compaction is skipped if kept messages still fit or no compressible span
   exists.
 - Model switching: proactive threshold checks use the active model’s window and settings.
   Overflow/length classification ignores messages produced by a different model; stale pre-compaction
   usage is ignored (agent-session.ts:3233-3250, model-override tests
   agent-session-compaction-model-overrides.test.ts). Existing compaction state is not undone on
   switch.

 2. Gev current state and the gap

 - Session owns an in-memory canonical history: Vec<Message> and rebuilds system content per request
   (ai/src/session.rs:557-630). Message already distinguishes User, Assistant with calls and
   ReasoningReplay, and a batched ToolResults message (ai/src/client/protocol.rs:218-300).
 - build_outbound() clones history, appends the system message and pending tail, redacts/bounds tool
   results, encodes JSON, and rejects requests over 8 MiB serialized bytes
   (ai/src/session/native.rs:10-11, :61-115). This check applies to both native and tool-free requests.
 - Initial sends over 8 MiB return Refusal::ContextTooLarge before commit (session.rs:1243-1247). After
   a drained native batch, a follow-up over 8 MiB currently:
     - sets replay_blocked,
     - does not extend canonical history with the completed assistant/result exchange,
     - ends the turn with an error notice,
     - and refuses later sends until reset (native.rs:415-469). This is a hard stop and conflicts with
       preserving complete execution history; the test pins it at ai/tests/se1_shell_context_bound.rs.
 - SOFT_CAP_TOKENS = 8000 is only a one-Enter warning based on host ChatMessage text (session.rs:29-31,
   :1232-1236; context.rs:24-33). It neither sees structured native tool history nor enforces a model
   window.
 - ModelInfo.context_length is parsed from provider /models discovery (ai/src/client/models.rs:10-36,
   :85-144) but is only used for display/pickers. AiConfig has no context-window or max-output metadata
   (config.rs:347-396).
 - Provider errors arrive as AiEvent::Error(String); there is no structured overflow classification
   (protocol.rs:362-376). Native validation rejects non-stop final reasons and validates tool batches
   (transport.rs:649-760); the tool-free path currently ignores finish_reason entirely
   (transport.rs:1514-1527).
 - Native batches commit atomically only after all slots settle, and ToolConsumption.message_index is
   computed from the 1:1 history layout (native.rs:415-469; ailog.rs:867-876). That index calculation
   must change once outbound projection can differ from canonical history.
 - Existing reusable strengths: execution/custody fence, staged batch drain, cancellation flags, exact
   wire-body logging, redaction and recording in both sync/embedded paths (ai/src/ailog.rs,
   ai/src/ailog/embedded.rs), ReasoningReplay, bounded tool results (50 KiB/2,000 lines,
   exec/mod.rs:122-159), and shared host drivers (cli/src/session_driver.rs, daemon retained sessions,
   editor panel).

 3. Proposed minimal Gev design

 ### 3.1 Replaceable context-strategy boundary

 Place the boundary in gev-ai between Session execution and outbound construction; do not add a
 registry, dynamic loading, or multiple production strategies.

 Proposed minimal interface shape (names illustrative):

 ```rust
   trait ContextStrategy {
       fn plan(&mut self, input: ContextInput<'_>) -> ContextAction;
       fn complete_generation(&mut self, result: GenerationResult) -> Result<ContextView,
 ContextError>;
   }

   enum ContextAction {
       Ready(ContextView),
       Generate(GenerationRequest), // plain system+user text, no tools
       CannotFit(ContextFitFailure),
   }

   struct ContextView {
       // ordered references: Canonical(message_index) or Synthetic(Message)
       // plus outbound wire positions for canonical tool results
   }
 ```

 - Session owns: lifecycle, turn/request state, canonical history, key resolution, provider call
   execution, cancellation, retry count/ordering, custody/execution fences, recording, and the hard
   transport bound.
 - Strategy owns: when a transformation is needed (model token pressure, byte-budget pressure, or
   classified provider overflow), which canonical messages to retain/replace, summary/transform
   generation policy, and its own checkpoint state. The initial production implementation is Pi-style
   summarization.
 - Provider adapter owns: exact wire encoding, normalized usage reporting, and
   overflow/truncation/request-size classification. Session passes the classification to the strategy;
   the strategy does not inspect provider JSON/error strings.
 - ContextInput should include: canonical history slice, pending tail, current route/model limits,
   usage anchor, pressure reason, and the local byte budget. GenerationRequest is plain text with tools
   disabled; Session runs it through the existing provider adapter with the same
   key/origin/cancel/transport rules. The provider adapter reports text, normalized usage, and
   classified finish/error.
 - ContextView is built from clones/references plus synthetic summary messages. Session applies
   existing redaction/bounds and serializes it. Strategy state never mutates or removes canonical
   history; reset/clear drops strategy state while raw history/recording remain untouched. Because raw
   history remains, a future strategy can even discard an old summary and rebuild from raw history on a
   model switch.

 ### 3.2 Token accounting (initial summarization strategy)

 - Estimate the full projected outbound context, not host ChatMessage text: system prompt, message
   roles/text, retained ReasoningReplay, tool call names/arguments/extras, tool results, and the shell
   tool declaration/JSON overhead. Use conservative chars/4 (or a strategy-specific estimator).
 - If a trustworthy provider usage anchor exists for the current route and unchanged projected prefix,
   use normalized context tokens (total_tokens, otherwise prompt/input plus completion and
   provider-specific cache accounting normalized by the adapter) plus estimates for trailing messages.
   Invalidate the anchor on compaction/transform, failed/cancelled/aborted attempts, zero usage,
   route/model change, or any history replacement/pop. Otherwise use the full estimate. Ignore stale
   pre-compaction usage.
 - Keep Pi-style reserving: threshold = context_window - reserve_tokens; retention target =
   keep_recent_tokens. Exact defaults and fallback for unknown windows are owner decisions; when window
   metadata is missing, Pi disables proactive threshold compaction (contextWindow <= 0), so overflow
   recovery plus the 8 MiB guard remain the safe fallback.

 ### 3.3 Cut points and tool integrity for Gev messages

 - Define cut positions over canonical messages, never inside ToolResults and never between an
   assistant-with-calls and its correlated ToolResults message. Valid starts: User; Assistant without
   calls; or Assistant-with-calls together with its following complete result batch.
 - Prefer user-turn boundaries. If a turn is too large, support Pi-style split-turn summarization:
   summarize older complete turns normally and the prefix of the current turn separately/merged,
   retaining from a valid assistant/exchange boundary. This handles long tool loops without breaking
   replay.
 - Never include the system message in a summary; Gev rebuilds current system/tool content at request
   time. The summary is inserted as a synthetic user-role message with a clear “compacted context”
   wrapper, matching Pi’s projection shape.
 - Never transform while pending_batch is present or an execution/custody is active/incomplete. Only
   complete, atomically committed exchanges are eligible. A cancelled incomplete batch remains governed
   by existing explicit cancellation/recording rules.

 ### 3.4 Summary generation and storage

 - Initial strategy follows Pi: standalone tool-free provider request; serialize visible user/assistant
   text, tool call names/arguments, and bounded/truncated tool results (cap each result for summary
   generation, e.g. 2k chars); omit provider reasoning replay; accept a prior summary as update
   context; reject error, length-truncated, empty, or tool-calling output; record provider usage
   separately.
 - Store a strategy-owned checkpoint (summary, canonical coverage/boundary, tokens_before, estimate
   after, route/model, usage, trigger). This is not inserted into canonical history and does not
   replace raw log payloads. Gev currently has no durable session file; the checkpoint lives with the
   in-memory Session (including daemon-retained sessions) and clears on reset. Recording gets an
   explicit compaction event/summary payload while all earlier raw request/response and execution
   records remain append-only.
 - If a future durable session format is added, append checkpoints alongside raw entries as Pi
   does—never delete raw entries.

 ### 3.5 Requirements A and B as Session orchestration

 A. Proactive compaction before outbound requests

 1. Before initial dispatch and before every follow-up request (notably after a native batch is
    committed), Session asks the strategy to plan from canonical history + pending tail + current model
    limits.
 2. If token threshold or local byte budget is exceeded and layout permits, Session runs the strategy’s
    generation request (async, poll-driven, cancellable), checkpoint commit, then
    re-plans/re-serializes.
 3. Bounded progress: a transformation must remove/replace at least one canonical span; if the
    projection is still over threshold or 8 MiB, fail explicitly rather than loop or silently truncate.

 B. One overflow recovery attempt

 1. Provider adapter returns a structured failure: ContextOverflow (with detail/evidence), optionally
    distinct RequestTooLarge/TruncatedOutput, plus normalized usage where available.
 2. Session records the failed request/response in the log but does not surface it as the final error
    yet. Gev normally does not add failed provider responses to canonical history, so there is usually
    no canonical entry to omit. If a design later stores failed/length assistant responses in history,
    projection must omit the assistant and all correlated tool results together via strategy state—raw
    history stays.
 3. If recovery has not already been used for this failure cycle, Session asks the strategy to
    transform with overflow pressure. On successful checkpoint/projection, Session rebuilds outbound,
    verifies model limit (best effort) and the exact 8 MiB bound, and dispatches one retry with a new
    request ordinal in the same turn. Retry uses the same canonical history; no execution is
    redispatched.
 4. A second overflow, failed/cancelled summary, or still-oversized projection ends the turn with the
    existing error/notice path. A successful response (including a successful tool batch) or a new user
    message resets the one-attempt guard; repeated failure of the retried request never loops.

 Proposed transitions:

 ```
   Idle -> PlanningContext
   PlanningContext -> Requesting                    (fits, no transform)
   PlanningContext -> Compacting(kind)              (threshold | byte | overflow)
   PlanningContext -> Refused/Error                 (cannot fit; no dispatch)
   Compacting -> PlanningContext                    (summary committed; recheck)
   Compacting -> TurnEnded(error/cancelled)         (failure/cancel; no retry)
   Requesting -> Idle                               (completed final answer)
   Requesting -> BatchRunning                       (validated native tool batch)
   Requesting -> RecoveryDecision                   (classified overflow/truncation)
   BatchRunning -> commit assistant + ToolResults -> PlanningContext
   BatchRunning -> cancelled                        (existing explicit staging rules)
   RecoveryDecision -> Compacting(overflow)         (first attempt only)
   RecoveryDecision -> TurnEnded(error)             (attempt already used)
   Compacting(overflow) -> Requesting               (one retry, new request ordinal)
 ```

 ### 3.6 Preserving Gev invariants

 - Canonical history: move native batch commit ahead of outbound planning. Once a batch fully drains,
   append assistant + results to history regardless of whether a follow-up can be built. Compaction
   affects only outbound projection. Remove the current behavior where a follow-up 8 MiB failure drops
   the completed exchange and sets permanent replay_blocked (native.rs:415-469); reserve replay_blocked
   for actual replay-safety violations such as invalid arguments/reasoning route.
 - Incomplete batches / command replay: compaction never runs during an active/staged batch. Retry only
   reissues the provider request; execution IDs/invocations are untouched. If the model issues the same
   command again later, that is a new invocation, not Session replay.
 - Reasoning replay: retained assistant messages keep their ReasoningReplay; summarized-away assistants
   lose it with their range. Native route pinning remains; ReplayRequiresReset remains unless the owner
   explicitly changes that policy.
 - Consumption recording: compute ToolConsumption.message_index by scanning the actual ContextView’s
   outbound messages (match current invocation/provider IDs), not by summing canonical history lengths.
   Recording must distinguish compaction summary requests/events from conversation requests without
   breaking raw request logs.
 - Custody/cancellation: only Session’s existing execution fence admits commands. Cancellation during
   compaction cancels the summary worker, commits no checkpoint/retry, keeps complete batches, and
   applies existing user-tail cancellation rules. If canonical history shrinks below a checkpoint
   boundary (e.g. cancel popping a pending user message), invalidate strategy state; raw history
   remains the source of truth.
 - Embedded/daemon hosts: compaction stays inside Session and is driven by existing poll() calls.
   Driver continues to wait for TurnEnded; summary time counts against existing turn/non-execution
   budgets and cancellation/timeout paths. Daemon-retained sessions retain strategy state across turns;
   one-shot sessions drop it. Editor/daemon tool-free sessions gain compaction without a shell
   executor. Avoid new IPC Outcome variants unless host visibility is required; adding one would
   require an IPC version bump. Sync and embedded loggers must both record compaction events.

 ### 3.7 Two limits: keep both

 - Model token threshold: proactive, model-aware, strategy-owned; prevents provider overflow and
   controls cost. Recovery is compaction before dispatch.
 - Gev 8 MiB serialized-body bound: local, exact, Session-owned hard guard protecting
   allocation/transport independent of model window/provider. It must remain even when token estimates
   are within the model window.
 - For the 8 MiB limit there is no provider retry recovery because nothing is sent: compact older
   complete context and re-serialize; if a single retained user message or current complete batch still
   exceeds 8 MiB, fail explicitly—do not silently truncate or send.
 - Provider 413/request-size errors are a third, provider-reported condition. Pi classifies them as
   overflow and compacts. Gev should classify them separately from token overflow; whether they share
   the once-only recovery attempt is an owner decision.

 4. Trade-offs

 - Usage anchoring is accurate only while the prefix and route are unchanged; conservative estimates
   and reserve tokens are needed for tokenizer error and missing usage.
 - Pi-style cut/split-turn summarization preserves recent context but adds a model call, latency, cost,
   nondeterminism, and possible summary-input overflow (Pi truncates tool results but does not chunk
   arbitrary giant histories). A no-progress rule is mandatory.
 - Retaining a huge current message/tool result means compaction cannot always solve overflow,
   especially for a single oversized message.
 - The replaceable boundary adds one trait/stateful component but avoids coupling summaries to Session,
   hosts, or transport; no plugin machinery is needed.
 - Completing batches before follow-up planning is a behavior change from the current test-pinned hard
   stop, but is required to preserve completed execution history.

 5. Necessary tests

 - Accounting: usage anchor with prompt/completion/cache/total; trailing estimates;
   zero/error/aborted/missing usage; stale usage after compaction/cancel/model switch; structured
   message fields, reasoning replay, and tool schema included; provider normalization.
 - Cut/projection: retention budget; never split assistant tool calls from results; never cut at tool
   results; oversized trailing result fallback; split-turn summaries; repeated compaction boundaries
   and previous-summary update; canonical history byte-identical before/after; current oversized
   message fails without truncation.
 - Summary: tool-free standalone request, truncation in serialization, prior-summary update prompt,
   rejection of length/error/tool-call/empty output, usage recording, summary/checkpoint logging,
   secret redaction, cancellation, reset.
 - Limits: model threshold trigger/no-trigger; unknown window fallback; exact 8 MiB boundary on
   serialized bytes; compaction brings body under both limits; still-over fails before dispatch; no
   silent drop of complete batch.
 - Overflow/retry: structured classification for HTTP 400/413, SSE errors, and finish-length; explicit
   overflow compacts and retries exactly once; retry uses same canonical history and new request
   ordinal; complete batch preserved and execution called once; second overflow stops; compaction
   failure/cancel/no-progress stops without retry; queued/new-user reset; provider size vs token class
   distinction.
 - Hosts/custody/recording: embedded CLI default recording, daemon retained
   sessions/timeouts/cancel/close, editor tool-free path; compaction blocked during active
   execution/incomplete batch; cancellation/reset/drop; sync and embedded recording parity; native
   replay-route refusal preserved; existing hard-bound test replaced with retained-batch/compaction
   expectations.

 6. Minimal phased implementation plan

 1. Boundary and accounting foundation: introduce replaceable strategy/projection types with an
    identity strategy; move native batch commit before outbound planning; map recording
    tool-consumption indices from the projection; add model-limit metadata hook; normalize usage and
    structured provider failure/finish classification; verify byte-identical output and unchanged
    behavior.
 2. Initial summarization strategy + Requirement A: implement Pi-style token estimate/cut rules,
    structured summary request via Session with async cancellation/recording, checkpoint state,
    proactive threshold/byte compaction before sends and follow-ups, no-progress limits, and 8 MiB
    enforcement after projection. Keep raw history untouched and fix completed-batch retention.
 3. Requirement B overflow recovery: connect classified provider failures to Session’s once-only retry
    orchestration, summary recovery, retry ordering, cancellation/failure handling, and
    complete-batch/no-re-execution guarantees across embedded and daemon hosts.
 4. Hardening/owner-selected extensions: early-length rules (dependent on output-limit metadata),
    provider byte-size recovery policy, configurable defaults/model overrides, summary input chunking,
    IPC visibility if desired, and durable checkpoint support if Gev gains resumable sessions.

 7. Unresolved owner decisions

 - Source and fallback for model context-window/max-output metadata when /models is unavailable or
   reports none (skip proactive compaction vs conservative default vs explicit profile/provider
   fields).
 - Default reserveTokens/keepRecentTokens, safety margin, whether to expose settings, and whether the
   existing 8k soft-cap warning remains.
 - Whether provider 413/request-size and early length stops use the same one-retry recovery, and the
   length-recovery criterion when Gev does not currently send an explicit output limit.
 - Whether the 8 MiB local bound remains unchanged; policy for an irreducible oversized single
   message/current batch (fail vs alternative strategy).
 - Whether compaction state must survive process/daemon restart (no durable session store today), and
   where summary checkpoints/usages are represented in recording and daemon IPC.
 - Whether summary requests use the active model only, their output limit/input-size cap, and whether
   transient summary failures should retry.
 - Whether native history summarized away by compaction may allow endpoint/model switching, or the
   existing ReplayRequiresReset invariant remains absolute.
 - Exact retry-reset scope (per failed response vs per turn) and host-visible progress/notice behavior
   during recovery.