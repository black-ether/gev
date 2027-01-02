Agent: Pi
Start time: 2026-12-27 00:43:26 +0800
End time: 2026-12-27 01:37:52 +0800

- Outcome: Implemented intelligent tool-result trimming (CM sibling, projection-only). Long unpinned tool results at or above the configured byte threshold are numbered and noted on first full presentation, the model's summary block (or single-call standalone keep all) resolves per call at commit, full output is saved before replacement to `trimmed-results/`, later projections use summary/kept exact lines/pointer and strip consumed blocks while canonical history and recording stay raw. Profile settings, policy carry, retention, outcomes/events/CLI display and all required tests are in place; release binary grew from 10,917,376 to 11,109,888 bytes (+192,512, +1.76%).

## Requirements checklist

- [x] Added strict profile settings `intelligent_tool_result_trim = "on" | "off"` (default on; other values fail naming field) and positive `intelligent_tool_result_trim_threshold_bytes` (default 8192; validated at load) on the Part 3/Part 4 profile path, resolved into effective config, daemon dispatch, editor carry, show/capture/template; carried per turn in policy independent of `context_management`.
- [x] Implemented projection-only model-directed trimming for eligible unresolved long tool results in unpinned `ToolResults`: numbered first full presentation with verbatim solicitation note, parse explicit tagged summary blocks and optional keep ranges/all plus single-call standalone keep all, save artifact/spool or bounded_text to `<session>/trimmed-results/<sanitised-id>.txt` before replacement, replace from next request with summary/kept exact numbered lines/pointer (omitting every-line omit line), keep original on any failure/defect/no-smaller result, strip consumed blocks only from later projections without touching canonical history or recording.
- [x] Tracked per-session Pending/Trimmed/KeptAll/Declined state, consumed assistant indices, and per-dispatch presented-in-full calls; failed/cancelled/dropped batches and length-rejected or ladder-stubbed first presentations do not resolve/consume; pinned results never noted or replaced and trimmed-before-pin projects full after close.
- [x] Extended retention sweep/setup/with-session drop to `trimmed-results/` with live-session exemption and same entry points; CM and trim remain independent.
- [x] Emitted `Outcome::ToolResultTrim` and recording `tool_result_trim` call/path event, gray CLI line `trimmed · <call_id> · <first-line>`, ignored in editor, mirroring checkpoint shape.
- [x] Added tests: first noted/numbered/verbatim note then summary replacement with saved full bytes; ranges exact/numbers/omission and full-coverage no omission; keep-all tagged and standalone then never re-noted; irrelevant-style summary; missing block declines never re-noted; invalid ranges decline only that call while sibling resolves; injected save failure keeps original no outcome; pinned/no-noting and trimmed-before-close full projection; artifact-backed bytes; cancelled/dropped unresolved then later resolves; length-rejected retry re-attaches and stubbed first presentation re-attaches full; settings off raw/no files, CM-off + trim-on works without checkpoints, threshold below/at; invalid values name fields; retention days/with-session; stripping later projections while canonical/recording raw.
- [x] Windows-native verification only, named suites run once each (with documented fixture/flake reruns): gev-ai lib, context_segments, ai_session, se1_shell, se1_embedded_log, ai_client, ai_native_wire, cli_pipes, cli bin, tui check; no new suite added; release binary measured before/after; not-run reported.
- [x] Close out with Flowork record, commit on `feat/parallel-execution`, push cleanly.

## What changed

- `ai/src/client/config.rs`: added `IntelligentToolResultTrim` (`On` default, `Off`) with strict `parse`/`as_str`/`is_enabled` naming the field; `DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM`, `DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES` (8192); `AiConfig.intelligent_tool_result_trim` and `.intelligent_tool_result_trim_threshold_bytes` with defaults in `Default` and `config_for`.
- `ai/src/client/tests.rs`: strict parse/default test.
- `ai/src/profile.rs`: added raw `Profile` options, expanded strict allowed keys and unknown-key text, load-time validation naming the field (strict mode strings, positive integer threshold), render/capture/template output, `ProfileChanges` edit/clear spans, `apply_profile_limits` resolution, and public `Profile::apply_limits`; added validation/resolution/render/capture/edit test.
- `ai/src/session/tool_trims.rs` (new): sibling module with `State` map (`Pending`, `Trimmed { summary, keep, saved }`, `KeptAll`, `Declined`), per-dispatch presented-in-flight set, consumed-span map, canonical line split, first-presentation/note/replacement rendering, response block parser, keep-range parser, span stripping, call-ID sanitisation, collision-free save writer, and unit tests.
- `ai/src/session/segments.rs`: `SegmentPolicy` carries trim mode/threshold from config (`trim_enabled()`); retention sweep removes `trimmed-results/` alongside `segments/` under the same inactivity/live rules.
- `ai/src/session.rs`: added trim tracker field/reset, `Outcome::ToolResultTrim`, session-base/trimmed-results directory helpers, canonical result lookup, resolution at commit, save-before-replace with artifact-or-bounded_text content, size/keep validation, per-call independent outcomes/events, consumed-span recording, in-flight begin/clear lifecycle, retention drop cleanup for trimmed-results, and trim unit tests (artifact bytes, no-smaller decline).
- `ai/src/session/native.rs`: candidate selection at projection time (threshold, unresolved, unpinned), numbered+note rendering, replacement rendering, consumed-block stripping, pinned bypass, presented-in-full tracking after trimming/recovery shortening, `Outbound.presented_pending`, and resolution invocation in `commit_native_batch`; `cancel_native_batch` clears in-flight without resolving.
- `ai/tests/context_segments.rs`: added 17 integration tests covering the required first presentation/summary/pointer, ranges/full coverage, keep-all tagged/standalone, irrelevant summary, missing block, invalid ranges with valid sibling, save failure, foreign prose retention, both pinned scenarios, cancelled batch recovery, length-rejected retry, stubbed presentation, trim-off, CM-off+trim-on, inclusive threshold, and trimmed-results retention.
- `ai/tests/ai_client.rs`, `ai/tests/ai_native_wire.rs`, `tui/src/app/tests.rs`: added new `AiConfig` fields to explicit literals.
- `ai/tests/ai_session.rs`: mapped `Outcome::ToolResultTrim` in the outcome-name helper.
- `ai/tests/se1_shell.rs`: set `intelligent_tool_result_trim = Off` in `native_context_bound_shortens_newest_batch_and_keeps_later_sends_available`'s fixture (it pins the native context-bound ladder shortening behavior, not intelligent trim), per the prompt's fixture-adjustment note.
- `cli/src/embedded/live.rs`: shared `tool_result_trim_line` helper beside `checkpoint_line`, gray live line and identical plain line, plus unit test.
- `cli/src/profile_cmd.rs`: profile show lines and both capture constructors carry the new fields; added show/capture test.
- `tui/src/app/ai_panel/conversation.rs`: editor ignores `Outcome::ToolResultTrim`.
- `tui/src/app/ai_panel/selectors.rs`: run-only provider/model picks under a named profile call `Profile::apply_limits`, carrying the new and existing profile fields.

## How

- **Profile/policy path.** Both settings use the same raw-`Profile` -> validation -> `apply_profile_limits` -> `AiConfig` -> daemon/editor resolution path as the Part 3/4 knobs. `Profile::apply_limits` also covers the editor's run-only pick rebuild. `SegmentPolicy::from_config` carries mode and threshold per turn; trim behavior reads them independently of `SegmentPolicy::enabled()` (context management).
- **Projection.** `build_outbound` computes eligible unresolved unpinned calls from canonical history, passes the noted set into `project_messages`; first presentation renders `[tool result: id]`, right-aligned numbered lines, a blank line and the verbatim call-specific note. Resolved `Trimmed` calls render header/summary, exact numbered kept lines, and `Full output: <path>` (with `Other lines omitted. ` only for non-empty ranges not covering every line). Pinned results bypass noting/replacement and project canonical full; a trimmed result in segment 1 becomes full again when pinned at close.
- **Presentation tracking and resolution.** After all collapse/recovery/trim_to_fit passes, build_outbound marks a pending call presented-in-full only when the final projected content still equals its expected first presentation; dropped, stubbed or capped presentations are excluded. The set is installed on dispatch, replaced on recovery retry, and cleared without resolution by failed/cancelled/dropped/disconnected paths. Resolution runs only when the native batch commits or `finish_done` commits the assistant response, never at response receipt, so cancelled/dropped batches leave calls Pending.
- **Per-call resolution and save order.** Parsed blocks are matched only against presented pending call IDs; unknown/foreign tags stay prose. Duplicate or invalid blocks, empty summary, invalid keep, missing blocks, and save failures mark only that call Declined; valid sibling blocks resolve independently. Valid summary blocks are validated for keep ranges within canonical line count/ascending/non-overlapping, checked against the original bounded_text size (with full-range coverage accepted as required to render all lines without an omission marker), then saved to `<session>/trimmed-results/<sanitised>.txt` with `-2`, `-3` collision suffixes using artifact bytes when readable or bounded_text otherwise; only a successful save records Trimmed and emits outcome/event. Keep-all (`keep="all"` or single-presented standalone `keep all`, case-insensitive) records KeptAll without a saved file and projects unmodified thereafter; no outcome/event. Declined/missing never re-note.
- **Stripping/recording.** Only consumed valid blocks (Trimmed/KeptAll) and the consumed standalone line record exact byte spans against the canonical assistant history index; later projections remove those spans (and checkpoint strips when CM is on) while canonical history and recorded response payloads remain raw. Foreign, invalid and declined blocks remain as prose.
- **Retention/display.** `sweep_old_segment_files`, `setup_segment_retention` callers (session `set_config`, daemon startup), and `Session::drop` `with-session` cleanup now remove regular `trimmed-results/` files under the same inactivity and live-session rules, preserving logs/payloads. `Outcome::ToolResultTrim { call_id, path, summary }` drives the gray CLI line and is ignored by the editor; the recording event carries `call_id`, `provider_call_id` and `path`.

## Verification

Windows native only; no WSL/Linux commands, builds or tests were run. All named suites were run with default parallel harness; no new suite was added.

- `cargo test --manifest-path ai/Cargo.toml --lib`: exit 0; 727 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test context_segments`: exit 0; 45 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_session`: exit 0; 11 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test se1_shell`: final rerun exit 0; 94 passed, 0 failed, 0 ignored. An earlier run failed `native_context_bound_shortens_newest_batch_and_keeps_later_sends_available` by wait timeout while the fixture ran with trim default-on; the fixture now sets trim off (it pins the context-bound ladder). The next full run hit the pre-existing timing assertion `executor.calls() == 2` in `parallel_cancel_completed_but_uncommitted_keeps_single_result_per_call`; that test passed isolated and the final full suite passed.
- `cargo test --manifest-path ai/Cargo.toml --test se1_embedded_log`: exit 0; 6 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_client`: exit 0; 13 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire`: exit 0; 21 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --test cli_pipes`: exit 0; 54 passed, 0 failed, 0 ignored.
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: exit 0; 219 passed, 0 failed, 3 ignored (pre-existing ignored).
- `cargo check --manifest-path tui/Cargo.toml --all-targets`: exit 0.
- `cargo build --release --manifest-path cli/Cargo.toml`: exit 0. Baseline `target/release/gev.exe` before edits: 10,917,376 bytes; after: 11,109,888 bytes (+192,512 bytes, +1.76%). No new dependency was added.
- `git diff --check`: exit 0; all edited/new files normalized to CRLF.
- Not run: Linux/macOS builds and tests (standing Windows-only rule; reviewer verifies separately), and suites outside the named verification scope.

## Left over

- No known functional leftovers. Part 2 bypass lists were explicitly out of scope. The pre-existing untracked file `C：tempusage.txt` (not created or modified by this task) remains untouched. Changes are committed on `feat/parallel-execution` and pushed as requested.

## Original prompt


intelligent_tool_result_trim — implementation prompt
Branch feat/parallel-execution, baseline ffd1849. Part 1 of 2 (Part 2 adds the bypass lists; nothing here depends on it). Reasoning: high.
Add model-directed trimming of long tool results, as a sibling of the checkpoint/collapse machinery (CM Parts 1–4, all accepted). It is projection-only: canonical history and recording stay untouched, exactly like collapse. The decisions below are Jojo's rulings — implement them as stated.
The feature
When a tool result's bounded_text is at least the threshold (default 8192 bytes), its first full projection is rendered numbered, with a solicitation note appended inside the result's content. The model replies with a summary block naming the call. From the next request on, that result projects as the summary, any kept lines copied exactly, and a pointer to a saved copy of the full output. Any failure or non-answer keeps the original result.
First presentation (projection of an eligible, unresolved result)
[tool result: call_3]
 1| running 90 tests
...
97| 89 passed; 1 failed

[gev note: long result. Reply with
<tool_result_sum call="call_3">short summary</tool_result_sum>
Optionally add keep="line ranges" to keep exact lines.
Or reply "keep all". If the result is irrelevant, say why.
Then continue your task.]
Line numbers are right-aligned to the width of the last line's number, format <n>| <line>. The note text is verbatim as above with the result's own provider_call_id substituted. The note follows the last numbered line after one blank line.
Replacement (from the next request after a valid block)
With ranges:
[tool result: call_3]
One parser test failed.
 42| test parser::usage ... FAILED
 43|   expected 2, got 1
 44|   at tests/parser.rs:88
Other lines omitted. Full output: <path>
Summary only: header, summary, Full output: <path>. "Other lines omitted." appears only when ranges were kept and do not cover every line. Kept lines are copied from canonical bounded_text by line index — the same split the numbering used — so they are exact by construction, and keep their original numbers.
Configuration (Jojo's rulings)
Two new profile settings, on the same path as the Part 3 knobs and context_management (raw profile option, allowed keys, resolution into the effective config, daemon dispatch, editor profile carry, profile show/capture/template):
intelligent_tool_result_trim = "on" | "off" — strict parse like ContextManagement; anything else fails profile load naming the field. Default "on".
intelligent_tool_result_trim_threshold_bytes — positive integer, default 8192, validated at profile load.
Both are carried per turn in the policy resolved from the turn config, beside the CM fields in SegmentPolicy (or an equivalent sibling struct). Trim is independent of context_management: "off" there must not disable trim, and trim's "off" must not affect CM. Note the consequence for existing tests: fixtures that assert CM-off silence and also produce a long result need trim explicitly off in their config — adjust the fixture's config, do not weaken the CM-off assertions.
Mechanism
State: a per-session trim map keyed by provider_call_id — Pending / Trimmed { summary, keep ranges, saved path } / KeptAll / Declined — plus the set of history indices whose assistant text carried consumed blocks (for stripping, below). Follow the segment tracker's patterns in ai/src/session/segments.rs; a sibling module is fine.
Eligibility, judged at projection time in project_messages: bounded_text.len() >= threshold, trim enabled for the turn, no resolved state for the call, and the containing ToolResults message is not pinned at projection time (history index < first_segment_end). Pinned results are never noted and never replaced — including a result that was trimmed before segment 1 closed and becomes pinned at the close: the projection-time check makes the replacement simply stop applying.
Noting: build_outbound determines which results this dispatch notes (eligible + unresolved) and passes that set into project_messages, mirroring how armed is passed today. Noting registers Pending. A failed dispatch consumes nothing: the result stays Pending and the note re-attaches on the next full presentation.
Presented-in-full tracking: resolution may only judge a response against results that were actually presented in full in the dispatch that produced it. trim_to_fit can stub or cap a Pending result in its first presentation (byte-bound pressure or recovery shortening) — that presentation never reached the model and must not count. Carry a per-dispatch in-flight record (Pending call IDs presented in full), set at dispatch, cleared by fail_dispatch without resolving — the segment tracker's InFlight is the model.
Resolution at commit: parse the response text when the native batch commits (commit_native_batch / finish_done), beside segment closes — never at response receipt, so a cancelled or dropped batch resolves nothing and Pending survives.
Block grammar: <tool_result_sum call="ID">summary</tool_result_sum>, with optional keep="..." on the opening tag. keep is either all, or comma-separated items N / N-M (1-based, within the canonical line count, ascending, non-overlapping). Summary is the block body trimmed; empty summary is invalid.
A standalone line whose trimmed content is keep all (case-insensitive) counts as keep-all for a call only when exactly one Pending result was presented in full in that dispatch; with several presented, only the tagged form resolves each call.
Per-call independence: one response may resolve several calls; a defective block invalidates only its own call (→ Declined, original kept). Missing block for a presented call → Declined. Unknown or unpresented call IDs are ignored.
If the resulting replacement (summary + kept lines + pointer) would be no smaller than the original bounded_text, treat the block as Declined and keep the original.
Save before replace (Jojo's rule, same shape as file-before-collapse): on a valid summary block, first write the full output to <session dir>/trimmed-results/<sanitised call id>.txt (the session dir is the same one that holds segments/; sanitise the call ID to [A-Za-z0-9._-], others → _; dedupe with -2, -3 suffixes like segment files). Content: if the result has a spool artifact whose file reads successfully, copy its bytes — for capped outputs that file is the true full output; otherwise write bounded_text. If the write fails, the call is Declined and the original result is kept. Only a successful save records Trimmed.
Stripping: consumed blocks (and a consumed standalone keep all line) are stripped from later projections of the assistant message that carried them — canonical text untouched. Record the history index at resolution and strip in project_messages, analogous to strip_checkpoint_block at strip boundaries; tags for unresolved or foreign calls are the model's prose and stay.
Retention: extend the segment_retention machinery (sweep_old_segment_files, setup_segment_retention, the with-session drop cleanup) so trimmed-results/ files get the same treatment as segments/ files — same inactivity rule, same live-session exemption, same sweep entry points (session set_config, daemon serve() startup).
Display/recording: mirror the checkpoint — an Outcome::ToolResultTrim (or similarly shaped variant) emitted at resolution, a tool_result_trim recording event carrying the call ID and saved path, and a gray CLI line via a shared helper beside checkpoint_line: trimmed · <call_id> · <summary's first line>. The editor ignores the outcome, as it does the checkpoint outcome.
Tests (all required)
Noted first presentation (numbering, header, verbatim note with the right call ID), then summary-only replacement from the next request, pointer to a file whose contents equal the original text.
Replacement with ranges: kept lines byte-exact with original numbers, "Other lines omitted." present; ranges covering every line omit that line.
Keep-all via keep="all" and via the standalone line (single presented call); result projects unmodified afterwards and is never re-noted.
Irrelevant-style block (summary stating why) replaces like any summary.
Missing block → original kept, note never re-attached. Invalid ranges (out of bounds / descending / overlapping) → that call Declined, a sibling call's valid block in the same response still resolves.
Save failure (injected, in the style of the segment write-failure test) → original kept, no replacement, no outcome.
Pinned: a long result in segment 1 is never noted once segment 1 has closed; and a result trimmed before the close projects in full again after the close.
Artifact-backed result: saved file content equals the artifact file's bytes.
Cancelled/dropped batch carrying blocks resolves nothing; the calls stay Pending and resolve on a later response.
Length-rejected first presentation: Pending survives, note re-attaches on the retry's projection.
Ladder-stubbed first presentation (result stubbed by trim_to_fit in the carrying request): the response's missing block is not a decline; the note re-attaches when the result next projects in full.
Settings: trim "off" → byte-identical projections to today, no files; context_management = "off" + trim on → trimming works, no checkpoints; threshold knob (below → untouched, at → noted); invalid values fail profile load naming the field.
Retention: days:N sweep removes old trimmed-results/ files of inactive sessions and spares live ones; with-session removes them at session drop.
Stripping: later projections of the resolving response contain no <tool_result_sum> block; canonical history and the recording keep the raw text.
Verification scope (Jojo's standing rule)
Run tests Windows-natively only, named suites once each — no WSL or Linux runs. Linux verification is Ether's VM plus CI. If a test cannot run on Windows, or a failure looks Linux-specific, report it as not run and move on. Suites: gev-ai lib, context_segments, ai_session, se1_shell, se1_embedded_log, ai_client, ai_native_wire, cli_pipes, cli bin, tui check — plus any new suite you add.
Leave a Flowork task record for the run, as with the CM parts. Commit on feat/parallel-execution and push.
