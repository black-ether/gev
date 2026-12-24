# NT0 — Native SHELL tool calling migration design

**Verified baseline.** gev `f1bb59a3d79b81a9138522f099a3769b513d299c` includes `16fccd7`, which completed `-a/--agent`. Repository citations refer to that baseline. The design below is proposed. Live provider compatibility is unverified.

**Owner decisions.** SHELL is the only supported tool and uses native OpenAI-compatible Chat Completions. Remove textual SHELL and retire NEED entirely. Keep one Session and the existing executor. Run ordered batches sequentially at cutover. Cutover includes bounded individual results and private overflow capture and removes all cumulative attempt, round and observation limits. Anthropic-native and Gemini-native integrations are outside this migration. The [NT1 implementation plan](NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md) contains the delivery sequence.

## 1. Baseline lifecycle and disposition

| Stage | Verified source behavior | Disposition |
|---|---|---|
| Activation and ownership | `-a/--agent` enables SHELL for one eligible embedded ask. Profile activation, route conflicts, dispatch freshness and shell-aware default recording already exist. Scope preparation pins the cwd, shell and filtered environment. The editor and daemon lack a production shell owner. [CLI options](../cli/src/main.rs#L452), [prepare and freshness](../cli/src/prepare.rs#L186), [scope](../cli/src/prepare/shell_scope.rs#L16), [embedded owner](../cli/src/embedded.rs#L57) | **Retain** activation, eligibility, cancellation and logging. Modify advertisement to require an eligible attached scope and executor. |
| Request | `Session::send` validates selection/key/model, commits the turn and appends the user message. `dispatch_with` builds a prompt and sends flat role/content history with a common Chat Completions request builder. Transport owns origin-bound credentials, redirects, proxies, cancellation and timeouts. [Send](../ai/src/session.rs#L1262), [dispatch](../ai/src/session.rs#L1533), [body](../ai/src/client/protocol.rs#L206), [HTTP](../ai/src/client/transport.rs#L317) | **Modify** history and add native function encoding to the existing client. **Retain** endpoint config, discovery, HTTP, credentials and tool-free request shape. |
| Streaming | SSE reads first-choice content, reasoning and usage, ignores malformed JSON lines, and treats clean EOF or `[DONE]` as complete. Tool deltas and finish reasons are ignored. Session receives provisional events. [SSE decoder](../ai/src/client/transport.rs#L423), [stream loop](../ai/src/client/transport.rs#L543), [Session poll](../ai/src/session.rs#L2556) | **Modify** completion and add bounded native assembly behind the client boundary. Preserve ordinary tool-free stream behavior. |
| Arbitration | `finish_done` checks text for SHELL delimiters before parsing a NEED line. NEED uses host document fetch and appends synthetic user feedback. [Arbitration](../ai/src/session.rs#L2685), [SHELL parser](../ai/src/exec/mod.rs#L1168), [NEED parser](../ai/src/client/protocol.rs#L31), [fetch](../ai/src/session.rs#L2767) | **Replace** text-based shell arbitration with native admission. **Remove** NEED parsing, dispatch, dispositions and fetch outcomes. |
| Execution and settlement | Session prepares `PreparedExecRequest`, dispatches one `ShellExecutor` worker, relays redacted progress, joins and reconciles custody. The owner's registry independently enforces the single-execution fence. [Prepare](../ai/src/session.rs#L1942), [worker](../ai/src/session.rs#L2067), [result](../ai/src/session.rs#L2436), [registry](../ai/src/exec/custody.rs#L1282) | **Retain** execution engine, IDs and fences. **Modify** the calling/result seam to bind each result to its native invocation. |
| Observation and continuation | SHELL formats a sanitized excerpt, escapes markers, inserts a user message and redispatches. Counters enforce four fetch rounds, 16 shell attempts and 256 KiB of observations, with a synthetic must-answer instruction. [Limits](../ai/src/session.rs#L64), [feedback](../ai/src/session.rs#L1840), [terminal processing](../ai/src/exec/terminal.rs#L179) | **Replace** user feedback with tool-role results. **Remove** the old markers, protocol prompt syntax, cumulative counters and must-answer path in the cutover. Preserve per-process bounds and the separate input warning. |
| Host outcomes and recording | `AnswerSink` commits only final text. Daemon wraps serialized `Outcome` in `Event::Engine`. Recording uses worker response sidecars, retrieval/execution events and one consumption link per follow-up. Retained provider history is in memory. [Outcomes](../ai/src/session.rs#L241), [daemon events](../cli/src/session_driver.rs#L74), [logger](../ai/src/ailog.rs#L862), [replay checks](../ai/tests/support/d2_replay.rs#L19) | **Modify** native activity, recorded provenance and IPC as required. **Retain** legacy log readability, final-answer delivery, cancellation and custody. |

### NEED removal boundary

Remove the dedicated `Capabilities.need` flag and all active profile/config serialization, freshness, CLI and editor controls for it. Existing profile files may contain a retired `[capabilities].need` key. Accept and ignore that specific old key on read so SHELL and unrelated settings remain usable. New writes omit it. Preserve existing validation for other unknown keys. Remove `HostDocument`, `fetch`, `Fetched` and per-host adapters or IPC fields only where they served NEED. The CLI and daemon still need the document payload and outline data used to construct the initial context. Preserve file/stdin snapshots, context-policy selection, editor target/selection and proposal inputs, outline metadata and document-free Q&A. Remove textual fetch promises from prompts while preserving context descriptions. [Profile parse](../ai/src/profile.rs#L379), [CLI profile display](../cli/src/profile_cmd.rs#L206), [editor settings](../tui/src/app/ai_panel/settings.rs#L242), [document assembly](../cli/src/document.rs#L300), [daemon document](../cli/src/daemon.rs#L709), [editor context](../tui/src/app/ai_panel/context.rs#L710), [retrieval module](../ai/src/retrieval.rs#L50)

## 2. Verified checks and proposed disposition

The model composes command text and the pinned shell interprets it. Commands run as provided. Syntax, missing programs and dependency failures surface through ordinary shell or OS errors. Gev checks the envelope, authorization, transport, resources and ownership. No classification, semantic validation, dependency detection, approval cards or separate validation requests are needed.

| Check | Disposition |
|---|---|
| Markers and strict textual grammar | Remove marker and surrounding-text checks. Replace them with native envelope and typed argument checks. Require a JSON object, declared fields and correct types. Reject duplicate/unknown keys by default. No coercion or repair. [Current parser](../ai/src/exec/mod.rs#L1295) |
| Command and timeout | Preserve command whitespace, reject NUL and retain the 128 KiB command ceiling and native encoded argv/env limits. Let an empty command reach the shell once launcher tests prove they deliver an explicit empty operand. The Unix and Windows façades currently reject it. Preserve 120 s default, positive timeout and 600 s clamp with reporting. [Constants](../ai/src/exec/mod.rs#L1175), [Unix transport](../ai/src/exec/unix_shell.rs#L355), [Windows transport](../ai/src/exec/windows/transport/encoding.rs#L288) |
| cwd | Resolve absent or empty cwd to the pinned base, preserving lexical resolution, NUL rejection and absolute-path checks, including drive-relative Windows cases. Drop duplicate Session/worker existence probes once native failures are covered. Remove backend existence probes only if the Unix chdir handshake or native Windows launch yields truthful `SpawnFailed` and settled resources. Preserve host base-directory eligibility. No cwd fallback. [Session](../ai/src/session.rs#L1989), [worker](../ai/src/session.rs#L2165), [Unix pinned validation](../ai/src/exec/unix_shell.rs#L281), [Unix chdir](../ai/src/exec/unix.rs#L1980), [Windows validation](../ai/src/exec/windows/transport/encoding.rs#L288) |
| Executable | The worker's file probe duplicates platform validation. Remove it once equivalent launch failure is tested. Keep absolute pinned resolution, excluded-PATH discovery and launcher/dialect checks, including PowerShell 7 versus 5.1 and native Git Bash versus WSL. Ordinary disappearance after pinning can surface as a spawn error. [Discovery](../cli/src/prepare/shell_scope.rs#L71), [Windows launcher check](../ai/src/exec/windows/transport/encoding.rs#L328) |
| Safety and ownership | Retain capability/host admission, filtered deterministic environment, shell-init isolation, descriptor/handle/console guarantees, stdin EOF, bounded capture, credential redaction across fragments and truncation seams, timeout/cancellation, custody and cleanup. Preserve Windows resource admission and native job limits, and Unix's established supervision guarantees and limits. [Execution scope](../ai/src/exec/mod.rs#L931), [collector](../ai/src/exec/collector.rs#L467), [platform invariants](ENGINEERING.md#shell-execution-invariants) |

Keep refused, provably never started, exited, signalled, timed out, cancelled and uncertain outcomes distinct. Provider errors and uncertain execution must never trigger an automatic rerun. Repeated command text in a separately accepted provider response is a new invocation.

## 3. Reference findings

### Pi — primary reference

Inspected the upstream checkout at `9c039eab0534881fc42effd3e05d296fbbff267d`.

- Pi's typed schema yields a function declaration. Bash takes a command and optional timeout and can spill output after truncation. Assistant text, thinking and tool-call blocks are distinct. A result message carries the call ID, name, content and error state. Adopt the separate message roles and small schemas. [Types](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/ai/src/types.ts#L454), [Bash](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/durable/src/tools/bash.ts#L10)
- Its Completions codec converts tool schemas and reconstructs assistant calls and tool results, with compatibility controls for strictness, null assistant content, tool-result names, tools with history and reasoning replay. It assembles by index with ID lookup, fills names once, and validates incremental arguments separately from final response disposition. Gev can buffer and decode once because it needs no argument preview. [Assembly and completion](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/ai/src/api/openai-completions.ts#L405), [Encoding](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/ai/src/api/openai-completions.ts#L1111), [Reasoning carriers](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/ai/src/api/openai-completions-reasoning.ts)
- Its agent loop can emit completion events as tools finish and still append tool-result messages in assistant source order. Adopt that distinction. Pi's hooks, steering, grammar tools and cross-API transformations are outside this scope. [Batch loop](https://github.com/earendil-works/pi/blob/9c039eab0534881fc42effd3e05d296fbbff267d/packages/agent/src/agent-loop.ts#L518)


### Hermes — secondary reference

Inspected Hermes Agent at `bfc3c81caa2837c53baa6930c3c9a458b1c0acc0`.

- It converts registry schemas to function definitions. Its accumulator joins argument parts once, assigns repeated names, normalizes integer IDs and distinguishes reused indices from changes to IDs on continuation fragments. Use these cases as endpoint fixtures. Ambiguous fragments stay a failure in gev's standard codec. [Schemas](https://github.com/NousResearch/hermes-agent/blob/bfc3c81caa2837c53baa6930c3c9a458b1c0acc0/tools/schemas.py#L102), [Accumulator](https://github.com/NousResearch/hermes-agent/blob/bfc3c81caa2837c53baa6930c3c9a458b1c0acc0/agent/chat_completion_helpers_tool_calls.py#L8)
- Hermes keeps separate reasoning carriers and normalized tool calls in assistant history, with provider-specific projection on send. Result handling preserves call IDs, supports bounded workers and interruption, and projects concurrent results in source order. Use the correlation and persistence patterns without its approval, argument repair or orchestration layers. [Assistant history](https://github.com/NousResearch/hermes-agent/blob/bfc3c81caa2837c53baa6930c3c9a458b1c0acc0/agent/chat_completion_helpers.py#L1605), [Result commit](https://github.com/NousResearch/hermes-agent/blob/bfc3c81caa2837c53baa6930c3c9a458b1c0acc0/agent/tool_executor.py#L1088), [Batch projection](https://github.com/NousResearch/hermes-agent/blob/bfc3c81caa2837c53baa6930c3c9a458b1c0acc0/agent/tool_executor.py#L1567)


The owner-supplied Ether batch rules are the scheduler contract in §7. The related local Ether report `../gev-docs/SE2-H-R2-RESOURCE-LIFECYCLE-ETHER.md`, §A and the H4 addenda, verifies the separate resource issue. A per-job ceiling acts as the aggregate with one active job. No separate Ether scheduler source was located in the checked references.


## 4. Native Chat Completions and Session

Extend `client::protocol` and the existing SSE decoder. Keep provider wire JSON inside the client. A small concrete record boundary is enough.

```text
Message = User(text) | Assistant { text?, reasoning_replay?, calls } | ToolResults(results)
NativeCall = { provider_call_id, name, arguments_json, ordinal }
ToolResult = { provider_call_id, invocation_id, status, bounded_text, artifact? }
PendingBatch = { origin: (turn, request), assistant, ordered_slots }
```

The assistant's original argument string is used for replay. Decode it once into the existing prepared execution path after acceptance. Session mints a local invocation ID per admitted call. The Session ID scopes it in recordings. Provider ID pairs the assistant call and tool-role message. Turn, request and ordinal identify the producer and position. Existing `ExecutionId`, `DispatchId` and `CustodyId` keep their execution/ownership roles. Repeated commands in distinct accepted responses are distinct invocations.

Advertise one tool only when the committed turn has effective SHELL and an eligible attached owner and scope. Preserve the explicit SHELL-unavailable diagnostic for ineligible embedded asks. Plain Q&A, the editor, daemon and `gev -c` carry no tools. The CLI's blank ask system prompt and `-c` command-generation cleaner stay in place. Provide the resolved dialect and default cwd in the tool description. Do not include an executable, environment, privilege or retention override.

```json
{
  "type": "function",
  "function": {
    "name": "shell",
    "description": "Execute one command in a fresh process with the resolved shell. cwd defaults to the pinned invocation directory. Larger output can include a private file reference.",
    "parameters": {
      "type": "object",
      "properties": {
        "command": {"type": "string"},
        "cwd": {"type": "string"},
        "timeout_s": {"type": "integer", "minimum": 1}
      },
      "required": ["command"],
      "additionalProperties": false
    }
  }
}
```

### Stream completion and failure

- Accumulate choice 0 `delta.tool_calls` by native index. Fill ID/type/name once, accept identical repeats, append argument fragments, and order calls by index. Collect provisional text and reasoning and any trailing usage independently. Keep the exact completed arguments string and either a decoded payload or its error. Bound frame, error-body, argument, call-count and reasoning allocations before accepting a response.
- Default SHELL authority requires `finish_reason: "tool_calls"` and `[DONE]`. Require every call to have a unique nonempty ID, an unambiguous index, function type and name. Any malformed SSE data, ambiguous identity, length/filter/provider failure, cancellation or disconnect blocks the entire tool batch even if some arguments are complete. Only a fixture-verified endpoint rule may accept a different terminal convention or unambiguous wire ID normalization. Legacy `function_call` is unsupported. Preserve tolerant text-only Q&A behavior.
- A valid envelope received for an advertised tool turn with malformed JSON, invalid fields or an unknown name receives a correlated error for that slot. An unsolicited call on a tool-free turn ends with a protocol error. If a compatible server refuses replay of a malformed argument string, report it and keep the transcript unusable for provider replay until reset or a verified compatibility rule applies. Never rewrite the input into a different action or retry a side effect automatically. [OpenAI streaming reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events), [Function calling](https://developers.openai.com/api/docs/guides/function-calling)

### Batch drain and atomic history

Check native calls before the empty-answer rule. Text in a tool response is provisional commentary and stays outside final stdout and editor proposal extraction. Stage the assistant and ordered result slots in Session. Use the existing poll loop and single worker. Each slot yields one terminal result. Continue with eligible siblings after an individual failure. If unresolved ownership prevents further launch, keep the custody charge and settle queued calls as refused under an explicit custody failure. No later command can pass the fence.

After drain, commit the assistant and all result messages together and dispatch one follow-up. The encoded history uses one assistant message with `tool_calls`, then one `role: "tool"` message with `tool_call_id` and text per slot, in invocation order. There are no synthetic user feedback messages. Example:

```json
[
  {"role":"assistant","content":"","tool_calls":[
    {"id":"call_a","type":"function","function":{"name":"shell","arguments":"{\"command\":\"echo alpha\"}"}},
    {"id":"call_b","type":"function","function":{"name":"shell","arguments":"{\"command\":\"echo beta\"}"}}
  ]},
  {"role":"tool","tool_call_id":"call_a","content":"[gev executed: exit 0]\nalpha"},
  {"role":"tool","tool_call_id":"call_b","content":"[gev executed: exit 0]\nbeta"}
]
```

Cancellation stops queued starts, signals the provider and worker, closes without redispatch and transfers unsettled execution to existing custody. Discard the staged exchange from outbound history. Record completed, cancelled and skipped slots and preserve earlier complete exchanges. Cancellation does not undo side effects. Fence late results and further admission by active generation. Preserve ordinary partial-answer behavior and report tool activity separately from final text. Version daemon IPC if its serialized contract changes.

### Compatibility and reasoning

Retain `stream: true` and `stream_options.include_usage: true` and omit the top-level `usage` extension. Omit `tools` on tool-free requests. Start with empty assistant content for tool-only replies. Add optional fields or encoding exceptions only for verified endpoints. Preserve reported-only model capability badges. A provider tool error stays on the selected provider. No automatic downgrade to a text protocol or fallback provider.

Keep provider replay data distinct from displayed reasoning and bind it to the original endpoint/model contract. Preserve `reasoning_content` on all required earlier assistant turns for direct DeepSeek tool use, including turns without a call. Preserve ordered OpenRouter `reasoning_details` intact if the selected upstream requires them. Keep aliases from duplicating displayed text. When required replay data is missing, oversized or incompatible, report a continuation failure. Preserve complete exchanges on provider/model switches and require a fresh conversation when the chosen route cannot replay them. Verify standard Chat Completions, the shipping OpenRouter default and a confirmed tool-capable route, direct DeepSeek thinking and a selected Ollama version/model if supported at release. [OpenRouter tool calling](https://openrouter.ai/docs/guides/features/tool-calling), [OpenRouter reasoning](https://openrouter.ai/docs/guides/best-practices/reasoning-tokens), [DeepSeek thinking](https://api-docs.deepseek.com/guides/thinking_mode/#tool-calls), [Ollama compatibility](https://docs.ollama.com/api/openai-compatibility)

## 5. Bounded results and private overflow at cutover

Retain the existing sanitized head/tail excerpt as the starting inline policy. Bound the complete individual result, including labels, status, cwd, capture counts, artifact metadata and diagnostics. Start the bounded spool at the collector's sanitized, credential-redacted stream before any middle bytes are dropped. Store only sanitized bytes, with streaming carry at split credentials and verified redaction-revision coverage. Withhold an artifact if that coverage cannot be proved. Retain current combined stdout/stderr order and cancellation/deadline supervision.

Hold each artifact privately in the Session until expiry or retirement. Use exclusive, symlink-safe creation under a verified owner-private directory, Unix modes and a verified Windows ACL or private root. Unix permission helpers alone do not provide Windows privacy. Bound each spool, total live disk, file count, memory, queue and writer deadline. Proposed starting points are the existing 50 KiB/2,000-line inline ceiling and up to 8 MiB per artifact and 64 MiB across live Session artifacts, subject to platform verification. Release quota and remove files on cancellation, reset and retirement as appropriate. Validate crash cleanup before enabling spill. Keep storage off the process kill/drain path.

After the writer settles, a result may include an absolute file path and exact available 1-based ranges in the **sanitized spool**, specifying partial last lines and any omitted output. A later SHELL command reads the range in its pinned shell. No other retrieval tool is involved. Slow disks, quota exhaustion, IO errors or cancellation can yield a partial range or no reference. Never report ranges that didn't persist or files that are unavailable. Keep the bounded inline result and its omission/status facts in every case. Define expiry and historical reference behavior explicitly so logs do not promise later readability.

Remove attempt, observation and round limits outright at cutover. Keep per-process timeouts, host time/cancellation policies and protocol resource limits. Bound outbound context and retained history independently of observation totals. If context cannot fit, fail explicitly or retire complete exchanges under a verified policy that preserves required replay data. No synthetic must-answer request. [Collector redaction](../ai/src/exec/collector.rs#L467), [Terminal processing](../ai/src/exec/terminal.rs#L179), [Private temporary files](../ai/src/temp.rs#L73)

## 6. Recording and gevh

Retain session/turn/request IDs, JSONL envelope, scrubbed request and response sidecars, usage, loss accounting, exactly-once request ends and the footer. Add an explicit native protocol marker and ordered response call metadata. The worker can report provider IDs and raw completion facts. Session acceptance records the authoritative link from originating request and ordinal to invocation ID. Record each terminal slot outcome, distinguishing refused, failed, cancelled and skipped. Add native IDs to execution records without changing the meaning of dispatch, acquisition or custody evidence.

Replace the single follow-up link with an ordered list containing origin turn/request, invocation ID, provider call ID and actual tool message index in the outbound request, including its system prefix. Commit and log distinct facts for completed batches and actual follow-up sends. Later history appearances are replay context. Redact both outer JSON and argument strings, including malformed arguments. Keep trusted local IDs usable where wire values are scrubbed. Record overflow metadata without duplicating the file. Both synchronous and embedded recording paths must enforce the same policy.

Existing gevh projects request and response text and recognizes historical retrieval. It cannot link native batches or tool messages. Update its adapter or coordinate release fixtures so it reads legacy and native recordings, preserves historic `need` and `retrieval` data, and joins new activities by explicit producer/result/consumer links. Missing records remain gaps. No conversion of old recordings or executable replay. [gevh adapter](https://github.com/black-ether/gevh/blob/bf78e74ed73086cd607c93bad55512bfafc6c2cd/src/session/gev.rs#L156), [Existing recording compatibility](SE3-D-IMPLEMENTATION-PLAN.md)

## 7. Deferred parallel execution

Use the owner-provided Ether batch model. Preserve invocation-order admission, independent failures, all-batch user cancellation, ordered results, one provider redispatch after drain and no cross-turn overlap. At the later milestone, use **10 as the default and hard per-Session ceiling**, with a user-adjustable lower limit in the existing user profile `<gev config root>/profiles/agent.toml`. The observed Windows path is `C:\Users\ncode\.config\gev\profiles\agent.toml`. Use the normal profile resolver and validate the setting there at that milestone. The exact key is a proposal for that later work. No setting or parallel execution lands in NT1. [Profile path resolution](../ai/src/paths.rs#L134)

Replace single-worker/hold/progress fields with per-invocation state only when implementing parallel admission. Extend the registry's single-active/zero-deposit fence to atomic capacity reservations. Keep a charge for pending, retained or unresolved ownership until settled. Prevent double-charging a worker and its custody token. Windows checks commit once per admitted job and applies a per-job ceiling. Prevent concurrent jobs from spending the same headroom and account for aggregate process, handle, collector and spool commitments. Unix lacks equivalent commit protection and needs a verified operator resource envelope. Preserve all ownership and cancellation guarantees. [Session fence](../ai/src/session.rs#L1508), [Registry reservation](../ai/src/exec/custody.rs#L1282), [Windows resource admission](../ai/src/exec/windows/resources.rs#L125)

## 8. Remaining design decisions

Before cutover, confirm the supported endpoint/model list, exact native response bounds and endpoint-specific finish exceptions. Verify result, spool and history limits and release behavior under disk failures and abrupt process exits. Confirm recording fields, gevh coordination and whether daemon IPC must change. The current document provides source and design evidence. The NT1 plan specifies implementation gates.
