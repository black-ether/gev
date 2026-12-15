# C2 — Profile-controlled NEED capability

- Outcome: done — implemented, locally verified, CI submitted; §5 pre-evaluation corrective round also done (all four profile-persistence suspicions reproduced and corrected, detached-session test added); **ACCEPTED by Jojo 2026-12-15 at tested revision `4ca9ab1` following Hana's E1 accept (§6, at `618ac2e`); closed and archived (§7)**
- What changed: named profiles gained a typed `[capabilities] need` toggle (default enabled); the shared Session enforces it from the turn snapshot, the protocol core omits NEED instructions when disabled, and the research log records the effective capability per turn and classifies disabled NEED-shaped text as syntactic, never executed. §5: scalar appends now land in the top-level space, capabilities headers are decoded, dotted-key/inline-table capability forms edit in place, and clearing rescues the header comment
- How: five reviewable stage commits on `cli-daemon-g1` (contracts record, schema, prompt, enforcement/observability, tests, map + close-out), plus three §5 commits (reproduction record, fixes, detached test); full untruncated suites at the final revisions with cargo's own exit codes (§4, §5.3)
- Left over: CI runs submitted, not polled (recorded in §4 and §5.3); Hana's evaluation is the gate; not merged to main; no C2 item left unverified locally
- Binary size: gev 13,776,160 → 13,837,736 bytes; gev-editor 53,702,296 → 56,298,144 bytes (release builds on this VM before the first edit vs at close — the editor delta includes unrelated relink variance of the shared target dir, no new dependency was added)

Agent: Ether
Started: 2026-12-15T01:43:25+08:00
Completed: 2026-12-15T02:06:14+08:00
Status: done — accepted by Jojo 2026-12-15, closed and archived (§7). Not merged to main.

Repository baseline: `cli-daemon-g1` @ `79466f1` (C1 accepted and archived), clean working tree.

## User prompt (verbatim)

# C2 — Profile-controlled NEED capability

C1 is accepted and archived at `79466f1`. Begin C2 on `cli-daemon-g1`.

## Objective

Make the existing NEED retrieval protocol independently configurable through named profiles.

This is the first capability toggle in gev's configurable behavior architecture. It must control execution, not merely prompt wording.

## C2.1 — Configuration contract

Extend the named profile schema with a capabilities section containing one implemented boolean setting:

```toml
[capabilities]
need = false
```

Use a typed capability configuration shared through gev-ai.

- Built-in default profile: NEED enabled, preserving legacy behavior.
- Named profile with omitted capabilities or omitted need: enabled.
- Explicit need=true: enabled.
- Explicit need=false: disabled.
- Unknown capability keys and invalid value types refuse through the existing strict profile-validation contract.
- No placeholder capabilities or speculative extension framework.

Update profile creation, capture, copying, display and management consistently. Preserve comments, unrelated fields, strict validation, containment and scoped-write guarantees established in C1.

## C2.2 — Execution enforcement

The shared Session engine must enforce the resolved capability.

When NEED is disabled:

- Model output matching NEED syntax is ordinary response text.
- No NEED-triggered document retrieval.
- No NEED-triggered redispatch.
- No fetch-budget consumption or fetch-cap follow-up instruction.
- No NEED-specific discarded-answer disposition.
- Preserve the actual response in conversation history.

Do not rely on the system prompt to prevent retrieval.

When enabled, preserve existing retrieval, cap, history, error and cancellation behavior.

## C2.3 — Prompt composition

Inspect the current context.rs protocol core and separate NEED-specific instructions from ordinary document/context instructions.

When disabled, omit built-in instructions that request NEED-based retrieval or promise that additional source can be fetched. Retain relevant document descriptions, user instructions and ordinary answer guidance.

Do not rewrite or sanitize user-authored system prompts.

Preserve enabled-mode prompt bytes wherever possible, including the legacy CLI empty-system-prompt pin and gev -c's specialized prompt.

Context policy and NEED capability are independent. Initial context assembly must not change merely because NEED is disabled.

## C2.4 — Shared enforcement and turn stability

Apply the capability through the shared resolved configuration across:

- Embedded CLI.
- Daemon CLI.
- Retained and detached sessions.
- gev-editor.

Do not create independent frontend-specific NEED switches.

The daemon continues resolving named profiles under its own authority.

Capability settings are part of the active turn's configuration snapshot. Edits between turns apply at the next turn boundary. Mid-turn edits do not alter active execution or redispatches.

Existing conversation history is preserved when a capability changes between turns.

Avoid a daemon protocol bump unless the actual wire schema requires one. The daemon already receives the profile identity and resolves its contents.

## C2.5 — Observability

Inspect both Session's NEED interpretation and client.rs request-end classification.

The existing logger must record the effective NEED capability per turn.

Disabled-mode output containing NEED syntax must not be falsely recorded as an executed retrieval or discarded retrieval request.

If retaining a distinction between syntactically recognizable NEED text and actual capability execution, name that distinction explicitly.

No new logging system.

## C2.6 — Verification

Use deterministic recording providers to verify:

1. Enabled behavior remains equivalent to the accepted C1 baseline.
2. Disabled NEED lines, section and find responses produce exactly one model request, zero retrievals and ordinary final-answer history.
3. Disabled-mode output containing NEED syntax is accurately classified in research logs.
4. Both capability states work across all three context policies.
5. Embedded CLI, daemon and editor enforce the same capability contract.
6. Retained sessions adopt between-turn capability edits.
7. An active NEED turn remains stable when the profile changes mid-turn.
8. Malformed and unknown capability settings refuse before provider dispatch.
9. Profile capture/copy/update preserve capability values and unrelated configuration.
10. Existing C1 isolation, session binding and PG1–PG6 guarantees remain intact.

Use complete test output and actual process exit codes at the exact committed revision.

## Scope exclusions

- No BIOS interface.
- No native tool calling.
- No shell execution.
- No additional capability toggles.
- No gevh integration.
- No PG7–PG10.
- No unrelated C1 maintenance.
- No merge into main.

## Procedure

Perform a brief source inspection and record the implementation contracts before changing production code.

Unlike C1, no separate assessment-approval round is required unless a material architectural conflict is discovered.

Implement through Flowork in reviewable commits. Run local verification, submit cross-platform CI without polling, and stop at awaiting-evaluation for Hana.

Keep C2 narrowly focused on making the existing NEED capability configurable and consistently enforced.

## §1 Source inspection — implementation contracts (recorded before production changes)

Inspected 2026-12-15: `ai/src/profile.rs`, `ai/src/session.rs`, `ai/src/context.rs`, `ai/src/client.rs` (AiConfig, `parse_need`, `run_request` request-end classification), `ai/src/ailog.rs` (`turn_effective_record`, `ResponseData.need_line`, `retrieval`), `cli/src/profile_cmd.rs`, `cli/src/session_driver.rs`, `cli/src/main.rs` (`resolve_selection`, freshness gate), `cli/src/daemon.rs`, `tui/src/app/ai_panel.rs` (resolution, freshness gate, prompt assembly at send).

Contracts:

1. **Typed capability config (C2.1).** A `Capabilities` struct with exactly one field, `need: bool`, lives in `ai/src/client.rs` beside `AiConfig` (the lowest shared type; `profile.rs` already imports from `client.rs`, so no cycle and no new module). `Default` is `need = true`. `AiConfig` gains `capabilities: Capabilities` (default enabled), so the built-in default profile and every legacy resolution path keep NEED enabled with no code change at their call sites. `Profile` gains `capabilities: Capabilities` (default enabled). No placeholder fields.
2. **Profile schema (C2.1).** `parse_profile` additionally admits the top-level key `capabilities`, whose value must be a TOML table containing only the key `need` with a boolean value. Unknown capability keys, a non-table `capabilities`, or a non-boolean `need` are `ProfileError::Malformed` — the existing strict-validation refusal. Omitted section or omitted `need` ⇒ enabled. The span editor (`find_assignment`) stops at the first table header, so scoped writes of the four scalar fields never reach into `[capabilities]`; capability writes need section-aware handling (contract 3).
3. **Scoped capability writes (C2.1).** `ProfileChanges` gains `need: Option<Option<bool>>` — `Some(Some(b))` sets it, `Some(None)` clears it (removing the `need` line; an emptied `[capabilities]` header is also removed so no dangling empty section remains). Setting appends a `[capabilities]` section when none stands, or replaces the `need` value span inside the existing section, preserving comments and unrelated bytes exactly as the scalar editor does. `update_profile` revalidates through `parse_profile` inside the transaction, as today. Raw file copy (`gev profile copy`) copies bytes verbatim, so it preserves capabilities by construction.
4. **Rendering / capture (C2.1).** `render_fields` writes `[capabilities]\nneed = <bool>` when the profile carries an explicit value in capture mode, and in plain render mode when `need` is disabled (enabled is the intrinsic default; omitting it in a plain create keeps files minimal, matching how other defaulted fields render). Captures (`render_capture`, and both CLI capture paths in `profile_cmd.rs`) write the resolved capability explicitly, so a frozen snapshot cannot drift. The commented template gains a commented `[capabilities]` / `# need = true` pair. `gev profile show` displays the effective NEED state (profile value and resolved value); `list` is unchanged apart from profiles remaining valid.
5. **Resolution (C2.1/C2.4).** `resolve_profile_config` sets `cfg.capabilities = profile.capabilities` on every exit path (normal, blocked stand-in, auth-rejection stand-in). `apply_profile_overrides` preserves the base config's capabilities when only provider/model change, and sets them from the profile on the re-resolution paths. The default regime (`resolve_for_use` / `config_for` / `blocked_config`) leaves the `AiConfig::default()` value — enabled. The editor's session-only model-pick path (`ai_panel.rs`, the `config_for` rebuild for a run-only pick) copies the profile's capabilities onto the rebuilt config, as it already copies `profile_name`. No other frontend builds a profile-regime config except through `resolve_profile_config`, so no frontend-specific switch exists.
6. **Session enforcement (C2.2).** `Session::send` snapshots the turn's capability into a session field (`turn_capabilities`) at commit, beside the existing loop counters; `finish_done` consults the snapshot, never the live config: when NEED is disabled it skips `parse_need` interpretation entirely — no fetch, no `fetch_rounds` increment, no must-answer injection, no `DiscardedNeed`/`RetainedNeed` disposition; the reply completes as `Final` and its exact text (already pushed to history as the assistant message) stands. When enabled, the existing code path is untouched. Mid-turn profile edits and even a mid-turn `set_config` cannot alter the snapshot (C2.4 turn stability); the next `send` re-snapshots from the then-installed config, and hosts install the freshly resolved config at each turn boundary as they already do (editor freshness gate adoption for named profiles, daemon `Driver::from_session`, CLI one-shot resolution). History is never touched by a capability change.
7. **Prompt composition (C2.3).** In `context.rs`, the shared tail of the protocol core is split at a named boundary: the answer instruction ("Answer the user's question about the target. Use the outline to locate anything else you need.") is ordinary guidance and stays in both modes; the NEED block (from "If the provided context is not enough…" through "…say what you could not verify.") is the NEED-specific part. Two phrases inside the per-policy context paragraphs promise fetchability — folded: "so fetch it before answering about it", view: "so fetch anything you need before answering about it", plus "Code gev fetched for you later is labeled…" in all three paragraphs. Disabled-mode variants: enabled-mode bytes are produced by the exact existing construction (`protocol_core` unchanged); disabled mode derives from the enabled text by (a) dropping the NEED block, (b) replacing the fetch-promising sentences with neutral wording that keeps the document description ("its source is not attached" / "the question concerns the document as a whole"), and (c) dropping the "[gev fetched: …]" label sentence-fragment. `system_content(cfg)` dispatches on `cfg.capabilities.need`; enabled ⇒ byte-identical to today (pinned by existing tests). Host prompts are never rewritten: the CLI's empty host prompt and `gev -c`'s command prompt pass through `dispatch_with`'s composition exactly as today — but the editor path (no host prompt) is where the protocol core lives, and a session with a host prompt under a named profile composes layer 1 + host prompt only, so NEED wording there is the host's own and untouched (the CLI ask's host prompt is empty; there is no built-in NEED text to omit). Initial context assembly (`context_message` / `folded_context_message` / `view_context_message`) is not touched at all: context policy and capability are independent.
8. **Observability (C2.5).** The distinction is named: **syntactic NEED text** vs **executed NEED**. `ResponseData.need_line` records syntactic recognition only; its meaning is fixed by the turn's effective capability. Changes: (a) `turn_effective_record` gains `"capabilities": {"need": <bool>}` from the turn's config — the per-turn effective NEED record; (b) the client worker (`run_request`) receives the turn's capability through `RequestTrace` (new field `need_enabled: bool`, set by `Session::dispatch_with` from the turn snapshot; the non-session `spawn_request` path defaults it to enabled, preserving legacy classification) and only classifies `need_line` when NEED is enabled — in disabled mode a reply containing NEED syntax records `need_line: None` (it was ordinary answer text, not a discarded or executed retrieval request), while the full response text remains in the sidecar as the final answer; (c) `Session::cancel`'s claim already records `need_line: None`. No `retrieval` event can occur in disabled mode because no fetch runs (contract 6). Turn aggregates (`need_rounds`) therefore stay 0 in disabled mode.
9. **Freshness (C2.4).** `freshness_change` deliberately does not compare capabilities — like `system_prompt_extra` and `context_policy`, a capability is behavioral profile content, adopted at the turn boundary (named-profile gate adoption / daemon re-resolution), not a security field whose change refuses a turn. This matches C1's D5 contents-at-the-boundary rule.
10. **No protocol bump (C2.4).** The daemon wire schema carries profile identity and resolved-config-independent payloads only; the daemon resolves the profile file itself. `AiConfig` is never serialized onto the wire. No bump.

No material architectural conflict was found; the design above follows the existing C1 shapes throughout.

## §2 Checklist

- [x] C2.1 Typed `Capabilities` in gev-ai; profile schema `[capabilities] need`; strict refusal of unknown keys / wrong types; defaults enabled (built-in, omitted section, omitted key)
  - Where: `ai/src/client.rs` (`Capabilities`, `AiConfig.capabilities`), `ai/src/profile.rs` (`Profile.capabilities`, `parse_profile`)
  - Evidence: gev-ai unit tests `c2_capabilities_parse_defaults_and_strictness`, `c2_capabilities_resolution_and_overrides` pass (gev-ai lib 324 passed, exit 0)
- [x] C2.1 Profile create/capture/copy/show/update preserve capabilities, comments and unrelated fields; scoped capability writes
  - Where: `ai/src/profile.rs` (`render_fields`, `render_capture`, `profile_template`, `set_need_span` via `ProfileChanges.need` / `update_profile`), `cli/src/profile_cmd.rs` (show + both captures), `tui/src/app/ai_panel.rs` (run-only pick rebuild)
  - Evidence: `c2_render_capture_and_template_carry_capabilities`, `c2_edit_need_span_preserves_comments_and_unrelated_fields`, `c2_update_profile_writes_capabilities_through_the_transaction`, CLI `c2_capture_and_copy_preserve_capabilities` pass
- [x] C2.2 Session enforces the resolved capability from the turn snapshot; disabled ⇒ ordinary final answer, zero retrieval/redispatch/budget use; enabled unchanged
  - Where: `ai/src/session.rs` (`turn_capabilities` snapshot at send commit; `finish_done` gate)
  - Evidence: `c2_disabled_need_forms_are_ordinary_final_answers` (all three NEED forms: 1 request, document never consulted, `Final`, exact history); enabled equivalence is the untouched code path plus the full pre-existing NEED suites (ai_session proofs 1/4, editor NEED tests, daemon NEED cap test) green in §4's runs
- [x] C2.3 context.rs NEED instructions separated; disabled prompt omits NEED requests/fetch promises, retains document description and answer guidance; enabled bytes unchanged; user prompts untouched
  - Where: `ai/src/context.rs` (`protocol_core_for`, `system_content_with`)
  - Evidence: `c2_disabled_core_omits_need_and_fetch_promises_for_every_policy` (enabled byte-identical pin, all three policies); wire-level system assertions in `c2_both_capability_states_across_all_context_policies`
- [x] C2.4 Shared enforcement across embedded CLI, daemon, retained/detached sessions, editor; no frontend switches; no protocol bump
  - Where: the one `Session` + `AiConfig.capabilities` path; daemon resolves the profile itself (no wire change — protocol stays v8)
  - Evidence: `c2_need_capability_across_embedded_daemon_and_retained_session` (binary level, all three modes + retained adoption); `c2_editor_disabled_need_reply_is_an_ordinary_answer`; detached sessions share the daemon's `Driver`/`Session` path and its pre-existing PG5 suites stay green
- [x] C2.5 Logger records effective NEED per turn; disabled NEED-syntax output classified as syntactic text, not executed/discarded retrieval
  - Where: `ai/src/ailog.rs` (`turn_effective_record` gains `capabilities.need`; the syntactic-vs-executed distinction named on `ResponseData.need_line` and `RequestTrace.need_enabled`), `ai/src/client.rs` (`run_request` classification), `ai/src/session.rs` (trace carries the snapshot)
  - Evidence: `c2_disabled_turn_log_classifies_need_text_as_syntactic` (effective record false; response sidecar `need: null` with full content; zero retrieval events; `need_rounds` 0)
- [x] C2.6 Verification items 1–10 with deterministic recording providers; full untruncated test output with real exit codes at the committed revision
  - Evidence: §4 — gev-ai exit 0 (324 lib + 36 integration), gev-cli exit 0 (164 bin + 65 cli_pipes + all other suites; requires TMPDIR on the workspace disk, see §4 note), gev-editor exit 0 (615 lib + 25 integration), rrg exit 0 (195 lib + 64 integration). Items map: 1 = untouched enabled path + full suites; 2/3/4 = ai_session C2 tests; 5 = cli_pipes C2 + editor C2; 6 = cli_pipes retained adoption + ai_session boundary test; 7 = ai_session mid-turn stability both directions; 8 = cli_pipes malformed-capability refusal (zero dispatch) + parse strictness tests; 9 = profile render/edit/update + CLI capture/copy tests; 10 = the full C1/PG suites in §4 all green
- [x] CI submitted on `cli-daemon-g1` without polling; stop at awaiting-evaluation
  - Evidence: §4 — run 49356077041 submitted for `35a2e39`, not polled.

## §3 Implementation log

- Stage E — MAP.md updated in the same change set (session/context/profile/ailog entries name the C2 capability); final verification and close-out (§4).

## §4 Final verification (at the committed revision, before the close-out commit)

Method (standing lesson applied): every suite ran with full output captured to a file; the exit codes below are cargo's own, never a pipeline's; tails were read.

- `git pull --ff-only`: already up to date; release rebuild after the pull: ai/cli/tui/root `cargo build --release` all exit 0.
- gev-ai (`cargo test` in `ai/`): exit 0 — lib 324 passed; integration 12 + 5 + 2 + 13 + 3 + 1 passed; 0 failed.
- gev-cli (`cargo test` in `cli/`, `TMPDIR` on the workspace disk): exit 0 — bin 164 passed (2 ignored), cli_pipes 65/65, cli_ask 11, cli_command 13, cli_delegate 27, cli_model 4, cli_recovery 1, cli_setup 3; 0 failed. Note: the first run without the TMPDIR override exited 101 with exactly the two known environmental `component_update` ENOSPC failures ("No space left on device" staging release archives on the 512 MiB /tmp tmpfs — the C1-recorded environmental failure, not a regression); the rerun with TMPDIR on the workspace disk is fully green.
- gev-editor (`cargo test` in `tui/`): exit 0 — lib 615 passed; integration 7 + 5 + 2 + 9 + 2 passed; 0 failed.
- rrg (`cargo test` at root): exit 0 — lib 195 passed; integration 46 + 9 + 3 + 4 + 2 passed; 0 failed.
- CI: run 49356077041 (workflow `test`, push of `35a2e39` on `cli-daemon-g1`) — submitted, observed queued once, not polled. https://github.com/black-ether/gev/actions/runs/49356077041

- Stage D — verification tests with deterministic recording providers (C2.6): ai/tests/ai_session.rs gains 4 C2 tests (disabled NEED lines/section/find = 1 request, 0 retrievals, Final history; both states × all three context policies with wire-system assertions and identical initial context; disabled-turn log classification — effective `capabilities.need=false`, response sidecar `need: null` with full content, zero retrieval events / need_rounds; between-turn adoption with history preserved + mid-turn snapshot stability in both directions via mid-turn `set_config`). cli/tests/cli_pipes.rs gains 1 binary test (embedded + daemon + retained session under `need=false`; malformed capability refuses before dispatch naming the unknown capability; retained session adopts a between-turn edit to `need=true` and fetches). tui gains 1 editor test (disabled NEED reply rendered as the ordinary answer, no fetch notice, exact history). Evidence so far: ai_session C2 4 passed; cli_pipes C2 1 passed; editor C2 1 passed.
- Stage C — Session enforcement and observability (C2.2, C2.4, C2.5): `Session` snapshots the turn's capabilities at send commit (`turn_capabilities`); `finish_done` runs the NEED interpretation only under the snapshot's enabled capability — disabled replies complete `Final` with their exact text in history, no fetch/redispatch/budget/disposition effects; redispatch prompts are composed from the snapshot (`system_content_with`); `RequestTrace.need_enabled` carries the snapshot to the client worker, whose request-end classification records a `need` line only when enabled (disabled NEED-shaped text is **syntactic NEED text**, named in `ailog.rs` on `ResponseData.need_line` and `RequestTrace.need_enabled`); `turn_effective_record` gains `capabilities: {need: bool}` per turn. No daemon protocol bump (no wire schema change). Evidence: gev-ai lib 324 passed.
- Stage B — prompt composition (C2.3): `context.rs` gains `protocol_core_for(policy, need_enabled)` and `system_content_with`; enabled output is byte-identical to `protocol_core` (pinned), disabled output drops the NEED block, the "[gev fetched: …]" label fragment and both per-policy fetch promises while retaining the document descriptions and the ordinary answer instruction; user layers pass through untouched (pinned even when they mention NEED). Evidence: gev-ai context tests 12 passed (1 new C2 test covering all three policies).
- Stage A — typed capability configuration and the profile schema (C2.1): `Capabilities { need }` in `ai/src/client.rs` on `AiConfig` (default enabled); `Profile.capabilities`; strict `[capabilities]` parsing (unknown key / non-table / non-boolean ⇒ Malformed); `resolve_profile_config` + `apply_profile_overrides` thread it on every path; section-aware scoped write (`ProfileChanges.need`, `set_need_span`) preserving comments/unrelated bytes; render/capture/template carry it (capture explicit, plain render only when disabled); `gev profile show` displays profile + effective NEED; both CLI captures freeze the resolved capability; the editor's run-only model-pick rebuild copies it from the profile. Evidence: gev-ai lib 323 passed (5 new C2 tests), gev-cli profile_cmd 6 passed (1 new capture/copy test).

## §5 Follow-up — pre-evaluation profile-persistence investigation (2026-12-15)

Agent: Ether (corrective round)
Started: 2026-12-15T02:12:30+08:00
Completed: 2026-12-15T02:33:22+08:00

### Follow-up prompt (verbatim)

C2's core implementation direction is approved. Before Hana's evaluation, investigate a narrow profile-persistence concern identified during source review at `35a2e39`.

1. `set_scalar_span` still appends missing top-level scalar fields at EOF. With an existing `[capabilities]` section, this may insert provider/model/prompt/policy into that table rather than the top level.

2. Verify model picking under a profile that has `[capabilities]` but omits its provider or model. Preserve the shared record_model_pick association guarantees established in C1.

3. Verify capability updates for valid TOML representations: quoted and escaped capabilities headers, dotted keys and inline tables. The parser and editor must agree on supported syntax.

4. Verify clearing the capability preserves unrelated comments, including comments attached to the table header.

Reproduce these suspected failures before changing anything. Correct confirmed defects and retain regression tests. Do not redesign the capability engine.

Also add one targeted detached-session test with NEED disabled, verifying final response collection, exactly one provider request and zero retrievals.

Record the findings and corrections, verify the exact committed revision, and stop at awaiting-evaluation for Hana.

No C3, BIOS interface or unrelated changes.

### Plan

- [x] Reproduce items 1–4 with failing regression tests at the pre-fix revision (`fea1ace` / production `35a2e39`); record observed behavior per item before any production change
  - Evidence: §5.1 — `cargo test --lib c2x_` at the unmodified tree: exit 101, 0 passed / 4 failed; all four suspicions confirmed
- [x] Correct confirmed defects only (span editor / capability editor agreement); no capability-engine redesign
  - Where: `ai/src/profile.rs` only — `set_scalar_span` + new `top_level_end` walk (item 1); `find_capabilities_section` header decoding via `parse_key` (item 3, headers); new `find_capabilities_value` / `apply_capabilities_value_edit` / `find_inline_need` for dotted keys and inline tables (item 3); header-comment rescue in `set_need_span`'s empty-section cleanup, via the factored `remove_assignment_line` helper (item 4)
  - Evidence: all four `c2x_*` tests pass; full gev-ai suite exit 0 (lib 328 = 324 + 4 new)
- [x] Item 2: verify `record_model_pick` association guarantees under a standing `[capabilities]` section (omitted provider, omitted model, different provider)
  - Evidence: `c2x_record_model_pick_with_capabilities_section` — omitted provider ⇒ `ProviderAndModel` with both written at the top level and `need = false` preserved; omitted model ⇒ `ModelOnly`; different named provider ⇒ `DifferentProvider` and the file byte-identical. The defect was item 1's append path, not the association logic (decided inside the locked transaction, unchanged)
- [x] Add one detached-session test (PG5 detached path) with NEED disabled: final response collected via attach, exactly one provider request, zero retrievals
  - Where: `cli/tests/cli_pipes.rs`, `c2_detached_turn_with_need_disabled_collects_the_final_answer` (unix; modeled on the PG5 client-death detached test: dispatch `--detach --profile quiet`, kill the client mid-turn while the provider stalls, release, wait for the slot to free, then `--attach`)
  - Evidence: passes — attach collects the NEED-shaped reply verbatim as the final answer (under NEED enabled it would have been discarded for a fetched redispatch's answer), `stub.bodies().len() == 1` (exactly one provider request ⇒ no fetch and no redispatch ⇒ zero retrievals), `stub.dropped() == 0`. This closes the §2/§4 gap noted in the original C2 record (detached sessions previously had no C2-specific test)
- [x] Full verification at the exact committed revision (untruncated output, cargo's own exit codes, TMPDIR on the workspace disk for gev-cli); push, submit CI, do not poll; stop at awaiting-evaluation
  - Evidence: §5.3 — verified at `4ca9ab1`, all suites exit 0

### §5.1 Reproduction (pre-fix, at `fea1ace`)

Method: four regression tests asserting the CORRECT behavior were added to `ai/src/profile.rs` (`c2x_*`) and run against the unmodified production code: `cargo test --lib c2x_` exited 101, 0 passed / 4 failed. A throwaway probe (deleted after the run) additionally isolated the dotted-key and inline-table sub-cases of item 3. All four suspicions REPRODUCE:

1. **Scalar append at EOF — CONFIRMED.** `c2x_scalar_append_lands_above_the_capabilities_section` fails: setting `provider` on `"[capabilities]\nneed = false\n"` appends `provider = "Alpha"` AFTER the `need` line, inside the section; the edited text re-parses as Malformed ("unknown capability 'provider'"). Root cause: `set_scalar_span`'s append branch pushes at EOF unconditionally, while `find_assignment` (correctly) never looks below the first table header. The same append branch serves all four scalar fields (provider, model, system_prompt_extra, context_policy) and both transactional writers built on `edit_profile_text` (`update_profile`, `record_selection`, `record_model_pick`). Because `update_profile` revalidates inside the transaction, the user-visible symptom is a refused write that changes nothing — not a corrupted file — but the write can never succeed while a `[capabilities]` section stands last and the field is missing.
2. **Model pick under `[capabilities]` — CONFIRMED (via item 1).** `c2x_record_model_pick_with_capabilities_section` fails at the omitted-provider case: `record_model_pick` returns Malformed ("unknown capability 'model'") and writes nothing — provider and model both appended below the header. The association logic itself (decided inside the locked transaction) is untouched by the defect; it is the shared append path that breaks it. The omitted-model and different-provider cases are covered by the same test and verified after the fix.
3. **Parser/editor disagreement on valid representations — CONFIRMED, in both failure shapes.** `c2x_capability_representations_parse_and_edit_in_agreement` fails at the first case. Observed per representation (all parse fine in `parse_profile`, need=false):
   - Quoted header `["capabilities"]`, literal header `['capabilities']`, escaped header `["capabilit\u0069es"]`: SET appends a second `[capabilities]` section ⇒ the edited text is invalid TOML ("duplicate key") and the transactional write refuses; CLEAR is a silent no-op (need stays false, the operation reports success). Root cause: `find_capabilities_section` compares the header's raw text to `capabilities` instead of decoding it with `parse_key`.
   - Dotted key `capabilities.need = false`: SET ⇒ duplicate-key invalid TOML (same appended section); CLEAR ⇒ silent no-op. The section editor has no notion of the dotted form.
   - Inline table `capabilities = { need = false }`: SET ⇒ duplicate-key invalid TOML; CLEAR ⇒ silent no-op. Same gap.
4. **Header comment lost on clear — CONFIRMED.** `c2x_clearing_capability_preserves_header_comment` fails: clearing `need` under `[capabilities] # why this profile is quiet` removes the whole header line including its trailing comment (output `provider = "Alpha"\n\n\n` — comment gone). Root cause: the empty-section cleanup in `set_need_span` deletes `header_start..body.start` wholesale, unlike the scalar clear, which rescues a trailing comment as its own line (the E2/N3 rule).

No suspicion failed to reproduce; nothing outside these four defects is changed in this round.

### §5.2 Corrections

All in `ai/src/profile.rs`; no capability-engine redesign, no parser change (the parser already accepted every representation — the editor was brought into agreement with it):

1. **Scalar append (item 1).** `set_scalar_span`'s append branch now inserts at `top_level_end(text)` — a new tokenizer walk (values skipped whole, dotted statements skipped by value) returning the first table header's line start, or EOF when no header stands. The EOF push remains only when the top-level space runs to EOF. Every scalar writer (`update_profile`, `record_selection`, `record_model_pick`, the editor/CLI scoped writes) shares this path, so all are fixed together. Regression: `c2x_scalar_append_lands_above_the_capabilities_section` (all four fields via `edit_profile_text` + re-parse, plus a transactional `update_profile`).
2. **Model pick (item 2).** No change to `record_model_pick` itself; it was broken only by defect 1. Regression: `c2x_record_model_pick_with_capabilities_section` (three association cases, §5 checklist).
3. **Representation agreement (item 3).** (a) `find_capabilities_section` now decodes the header key with `parse_key` (bare, basic-string with the full escape set, literal) and requires `]` after optional whitespace — quoted/escaped headers locate the real section, so set replaces in place and clear actually clears. (b) When no header section stands, `set_need_span` consults the new `find_capabilities_value`: a dotted `capabilities.need` assignment is edited at its value span (clear removes the line via `remove_assignment_line`, rescuing a trailing comment); an inline `capabilities = { ... }` table is edited inside its braces (`find_inline_need` locates the entry with a delimiter-bounded scalar span; set inserts `need` inside the braces when absent; clear removes the entry with one adjacent comma, and a table left empty loses its assignment line, comment rescued). Every path re-validates through `parse_profile` inside `update_profile`'s transaction, and the regression test re-parses after every edit: `c2x_capability_representations_parse_and_edit_in_agreement` (five representations × set + clear, inline insert, unknown-capability refusal in all three spellings).
4. **Header comment on clear (item 4).** The empty-section cleanup in `set_need_span` now rescues a comment trailing the header line (found after the header's closing `]`) as its own comment line before removing the header — the E2/N3 rule the scalar clear already applied; the scalar clear's copy of that logic was factored into `remove_assignment_line`, shared by both. Regression: `c2x_clearing_capability_preserves_header_comment` (header comment alone, and header + need-line comments together).

One implementation note: the first fix attempt at the inline-table entry span reused `value_end` for the entry's bare scalar, which scans to end-of-line and swallowed the closing brace (`capabilities = { need = true` — caught by the regression test's re-parse, exactly the parser/editor disagreement this item exists to prevent); `find_inline_need` now bounds bare scalars at their delimiter.

### §5.3 Final verification (at the exact committed revision `4ca9ab1`)

Method as §4: `git pull --ff-only` first (already up to date), release rebuild of all four packages (ai/cli/tui/root `cargo build --release`, all exit 0), then every suite with full output captured to a file; the exit codes below are cargo's own, never a pipeline's; tails read. Working tree was clean at `4ca9ab1` throughout the runs (only this record was written afterwards).

- gev-ai (`cargo test` in `ai/`): exit 0 — lib 328 passed (324 + the 4 new `c2x_*` regressions); integration 12 + 5 + 2 + 13 + 3 + 1 passed; 0 failed.
- gev-cli (`cargo test` in `cli/`, `TMPDIR` on the workspace disk): exit 0 — bin 164 passed (2 ignored), cli_pipes 66/66 (65 + the new detached test), cli_ask 11, cli_command 13, cli_delegate 27, cli_model 4, cli_recovery 1, cli_setup 3; 0 failed.
- gev-editor (`cargo test` in `tui/`): exit 0 — lib 615 passed; integration 7 + 5 + 2 + 9 + 2 passed; 0 failed.
- rrg (`cargo test` at root): exit 0 — lib 195 passed; integration 46 + 9 + 3 + 4 + 2 passed; 0 failed.
- CI: run 49361680559 (workflow `test`, push of `31b42ed` on `cli-daemon-g1`) — submitted, observed queued once, not polled. https://github.com/black-ether/gev/actions/runs/49361680559

§5 status: awaiting-evaluation (Hana) — not merged to main. No C3, BIOS or unrelated changes were made; the one pre-existing warning observed (`unused import: HostPromptKind` in `ai/src/session.rs`) was verified present at the pre-§5 baseline and left untouched.

## §6 Independent E1 evaluation (2026-12-15) — accept

Agent: Hana (independent evaluator)
Started: 2026-12-15T09:58:23+08:00
Completed: 2026-12-15T10:26+08:00

### 6.0 Jo's prompt (verbatim)

> Perform independent C2 E1 evaluation on `cli-daemon-g1`, record
> revision `0540e13`, tested revision `4ca9ab1`.
>
> Read the C2 task contracts, implementation record and §5
> corrective round.
>
> Focus on the following guarantees:
>
> 1. **Execution:** disabled NEED lines, section and find responses
> remain ordinary final answers, with exact history, one provider
> request, zero retrievals and no fetch-cap behavior.
>
> 2. **Compatibility:** enabled and omitted-capability
> configurations preserve C1 behavior, including legacy CLI prompts
> and command generation.
>
> 3. **Prompt composition:** disabled built-in NEED instructions
> and fetch promises are absent across all context policies.
> Initial context and user-authored instructions remain unchanged.
>
> 4. **Host consistency:** independently verify embedded CLI,
> daemon, retained sessions, detached sessions and editor. Include
> editor session-only provider/model selections to verify
> capability preservation.
>
> 5. **Turn stability:** verify between-turn capability changes
> apply and mid-turn changes in either direction cannot affect the
> active turn or its redispatches.
>
> 6. **Observability:** compare actual request bodies, final
> responses, effective capability records, NEED classifications
> and retrieval events. Disabled NEED-shaped output must not be
> classified as executed retrieval.
>
> 7. **Persistence:** independently reproduce the four
> pre-correction failures and verify their fixes. Exercise valid
> quoted/escaped headers, dotted keys, inline tables, missing
> top-level fields, model picks, capture/copy and comment
> preservation. Verify semantic changes and unrelated text
> preservation.
>
> 8. **Strict validation:** malformed capability values and
> unknown keys refuse before provider dispatch.
>
> Check CI run 49361680559 and reconcile the reported
> verification counts.
>
> Reuse established C1 and PG1–PG6 evidence where the relevant
> code is unchanged. Concentrate on C2 and its persistence changes
> rather than repeating the entire C1 evaluation.
>
> Distinguish reproduced defects from source-inspection concerns
> and maintenance recommendations.
>
> Record the independent verdict through Flowork.
>
> No production changes, no C3, no BIOS or slash-command
> interface, no unrelated refactoring, no merge into main.

**Verdict: accept.** All eight guarantee areas hold under
independent probing; no defect was reproduced at the tested
revision. The four §5 pre-correction failures reproduce at
`fea1ace` and are fixed at `4ca9ab1` under the same probe shapes.
This is a recommendation to accept, not acceptance itself and not
a merge. Status remains awaiting Jo's acceptance.

Evaluated: record tip `0540e13` (remote tip verified exactly at
start; `4ca9ab1..0540e13` is task-file only), tested revision
`4ca9ab1`, branch `cli-daemon-g1`, baseline `79466f1` (C1
accepted). Jo was warned the fetched content had failed an
execution-risk check and explicitly approved building, testing,
running and recording before the persistence leg proceeded. No
production changes; temporary probe tests were appended in
evaluation worktrees, run, reverted, and every worktree verified
clean afterwards.

### 6.1 Method and evidence classes

[execution] = independently run here; [inspection] = source read;
[CI evidence] = run 49361680559 job record; [carried forward] =
C1 E1–E4 / PG1–PG6 evidence reused where the C2 diff does not
reach. Independent probes: 11 execution/host tests (6 engine, 4
CLI binary, 1 editor), a 10-test persistence suite run identically
at `fea1ace` and `0540e13` plus round-2 edges and a binary
counting-stub test, and full-suite reruns of all four packages.
Executor tests were rerun as one layer, never as the only layer.
The diff `79466f1..4ca9ab1` is 14 files, +2192/−70, all
C2-mapped; no Cargo.toml/lock change, `cli/src/daemon.rs`
untouched, protocol `VERSION = 8` at both ends — no protocol
bump, as claimed. MAP.md's C2 annotations spot-verified against
the code.

### 6.2 Execution, compatibility, prompt (guarantees 1–3)

[execution] Six consecutive disabled turns (NEED line, section
form, find form, prose-embedded NEED) produced exactly 6 provider
requests, the document was consulted 0 times, every reply
completed `Final` with exact 12-entry history, and no cap,
must-answer or fetched text ever appeared — no fetch-cap
accumulation past `MAX_FETCH_ROUNDS = 4`.

[execution] Compatibility: an omitted-capability configuration
given 5 NEED replies made 6 requests with 4 fetches, 4
`DiscardedNeed`, 1 `RetainedNeed` and the must-answer instruction
on the 6th body — cap behavior intact. CLI default, omitted and
`need = true` profiles each fetch and redispatch (2 requests);
the legacy empty system message
`{"content":"","role":"system"}` is byte-exact. `gev -c` under a
`need = false` profile sends a wire body byte-identical to the
default profile's, and a NEED-shaped `-c` reply prints verbatim
with 1 request.

[execution] Prompt composition on the wire, all three context
policies × both states: the user-authored NEED/fetch layer passes
verbatim in both states; the disabled built-in core contains no
"NEED" and no "fetch", keeps the answer guidance and document
description; the initial context message (real full/folded/view
assembly) is identical enabled vs disabled.

### 6.3 Hosts, turn stability, observability (guarantees 4–6)

[execution] Disabled NEED is enforced in embedded CLI, daemon,
retained session, detached session (executor's §5 test rerun
green, plus the shared Driver/Session path) and editor. Editor
session-only selection: a pick to Beta under `need = false` still
ends `Final` with 1 request and Beta's model on the wire; under
`need = true` the same pick fetches and redispatches. Caveat: the
pick was driven through the gate-reapply path that decides the
sent config; the pick-construction rebuild line itself is
[inspection] only (private method unreachable from tests) and
reads correct.

[execution] Turn stability: between-turn edits apply at the next
turn in both directions at engine, retained-session
(profile-file edits) and editor level, history preserved.
Mid-turn flips cannot affect the active turn: enabled→disabled
during a redispatch still fetched twice with the redispatch
prompt composed from the snapshot; disabled→enabled during the
first reply stayed `Final` at 1 request; a daemon retained
profile-file edit false→true mid-turn left the active turn
untouched and applied to the next; a daemon one-shot true→false
mid-turn still fetched.

[execution] Observability against actual bodies and logs: enabled
turn records effective `capabilities.need = true`, 1 retrieval
event, `need_rounds = 1`, sidecar `need = "NEED: lines 1-2"`;
disabled find-form turn records `need = false`, 0 retrieval
events, `need_rounds = 0`, sidecar carrying the full content
with `need = null`. Disabled NEED-shaped output is syntactic
text, never classified as executed retrieval.

### 6.4 Persistence and strict validation (guarantees 7–8)

[execution] One independent 10-test probe suite (public
`gev_ai::profile` API) run identically at both revisions: at
`fea1ace` exit 101, 2/10 pass (the 2 passes are strict
validation and capture/render, not §5 defects); at `0540e13`
exit 0, 10/10. All four §5 failures reproduce pre-fix and are
fixed post-fix under the same shapes:

1. Scalar append: pre, `provider` landed inside
   `[capabilities]` and re-parse failed Malformed ("unknown
   capability 'provider'"); post, all four scalars land above
   the header, values correct, `need = false` preserved,
   transactional all-at-once update succeeds.
2. Model pick with omitted provider: pre,
   `Err(Malformed "unknown capability 'model'")`, nothing
   written; post, `ProviderAndModel`, `ModelOnly` (omitted
   model), same-provider replace, and `DifferentProvider` with
   the file byte-identical.
3. Representations: pre, quoted-header and empty-inline set
   appended a duplicate `[capabilities]` (invalid TOML); post,
   12 representations × set/clear/re-set agree with the parser
   (quoted basic/literal, escaped header, dotted, dotted-quoted,
   dotted-spaces, inline, inline-tight, header-spaces,
   quoted/literal/escaped `need` key), plus empty-inline
   insert, inline clear-leaving-empty with comment rescue, and
   transactional set/clear on dotted/inline/quoted forms.
4. Header comment: pre, lost on clear; post, header, need-line
   and unrelated comments all survive set and clear.

[execution] Wider exercise, all pass: CRLF, no trailing newline,
empty/comment-only files, clear-when-absent byte-identical,
comment-only section, scalar clear/replace, a fake
`[capabilities]` inside a multiline prompt untouched
byte-for-byte. Parser-accepted TOML 1.1 inline forms (trailing
comma, in-table comment, multi-line inline) are edited in
agreement — no parser/editor disagreement. Duplicates,
`[[capabilities]]`, `[capabilities.need]` and unknown tables
refuse. Capture freezes the capability explicitly in both
states; plain render omits it only when enabled; the template
parses enabled. Unrelated text is byte-preserved in every edit
probed.

[execution] Strict validation: 13 malformed/unknown shapes
refuse at parse; at binary level, 8 profiles (need as
string/int/array/table across section/dotted/inline spellings,
unknown key in all three spellings, `capabilities = false`) all
exit 1 with naming errors and **0 provider requests** at the
counting stub.

### 6.5 CI and counts

[CI evidence] Run 49361680559 completed at head `31b42ed`
(task-file-only over `4ca9ab1`, so CI ran exactly the tested
tree): **10/12 success, 2 cancelled, 0 failed**; overall
conclusion "failure" is the cancellations, not a failed job.
Cancelled: `test (macos-15)` and `lifecycle (macos-15)`, both
with zero steps — cancelled while queued, never executed, the
same macOS-ARM runner pattern as C1. Those two legs are
CI-unverified, not failures. Windows test/lifecycle/installer
all executed and passed; macos-15-intel all three passed;
macos-15 installer executed and passed; ubuntu all three
passed. The record's "submitted, not polled" was accurate as
written.

[execution] Full suites rerun at `0540e13` (per-suite TMPDIR:
default for ai/tui/root, workspace-disk for cli), all exit 0,
0 failed, counts **exactly matching §5.3**: ai lib 328,
integration 12+5+2+13+3+1; cli bin 164 (2 ignored), cli_pipes
66, cli_ask 11, cli_command 13, cli_delegate 27, cli_model 4,
cli_recovery 1, cli_setup 3; editor lib 615, integration
7+5+2+9+2; rrg lib 195, integration 46+9+3+4+2. Executor C2
tests rerun green as a second layer (ai `c2_` 4/4, cli `c2_`
2/2 including the §5 detached test, editor `c2_editor` 1/1,
`c2x_*` 4/4, capture/copy 1/1).

### 6.6 Concerns and recommendations (not defects)

Source-inspection only; none reproduced, none blocking:

- The disabled prompt core is derived by string replacement over
  the enabled core. It is guarded by the executor's
  no-NEED/no-fetch test across policies, so drift would fail
  loudly; maintenance note only.
- Editor blocked stand-in configs carry the default enabled
  capabilities. Sends refuse under them, so no turn can execute
  or log under the wrong capability; copying the profile's
  capabilities onto the stand-in would be safer symmetry.
- The non-session trace default `need_enabled = true` has no
  production caller outside Session; legacy classification is
  preserved by construction.
- CRLF profile files get `\n` on inserted/rescued lines;
  unrelated bytes are untouched. The accepted grammar is
  TOML 1.1-wide but editor-consistent.
- Warnings in the suite logs (including the record's
  `HostPromptKind`) blame-date to ≤2026-12-14, pre-C2.

Unverified: the two cancelled macos-15 CI legs (test and
lifecycle) never executed; everything else in the brief was
exercised. C1 isolation/binding and PG1–PG6 guarantees are
[carried forward] — the C2 diff does not reach daemon, protocol
or lifecycle code, and the full suites above include their
retained tests green.

**Accept.** No production changes, no C3, no BIOS or
slash-command interface, no merge into main. Awaiting Jo's
acceptance.

## 7. Closure (2026-12-15)

Agent: Ether
Closed: 2026-12-15T10:30:40+08:00

### 7.0 Jojo's direction (verbatim)

> C2 is accepted at tested revision `4ca9ab1`, following Hana's independent E1 accept verdict at `618ac2e`.
>
> Close and archive C2 through Flowork using the same closure convention as C1.
>
> Preserve the implementation contracts, corrective round, independent evaluation and regression evidence.
>
> Record CI run 49361680559 accurately: 10/12 successful, two macOS ARM jobs cancelled without execution due to runner availability, zero completed job failures. Accepted with that verification limitation.
>
> Preserve the non-blocking findings and evidence limitations without beginning maintenance work.
>
> Update the roadmap to reflect the revised C3 direction: lightweight inline `/settings` and local slash-command handling in gev-editor, replacing the previously proposed BIOS-style settings interface.
>
> Do not implement C3 yet. No merge into main. Stop after closure.

### 7.1 Acceptance record

- **C2 — profile-controlled NEED capability — is ACCEPTED by
  Jojo (2026-12-15)** at tested revision `4ca9ab1` on
  `cli-daemon-g1`, following Hana's independent E1 accept
  verdict (§6, at `618ac2e`).
- The full record is preserved in this file: the source
  inspection and implementation contracts (§1), the
  checklist (§2), the five-stage implementation A–E (§3),
  the final verification (§4), the §5 pre-evaluation
  corrective round — all four profile-persistence suspicions
  reproduced at `fea1ace` before any production change
  (§5.1), corrected (§5.2) and verified at the exact
  committed revision `4ca9ab1` (§5.3), including the added
  detached-session NEED-disabled test — and Hana's
  independent E1 evaluation (§6), which re-exercised the
  guarantees and reproduced the §5.3 counts exactly.
- **CI record, stated accurately:** run 49361680559 at
  `31b42ed` (task-file-only over the tested tree `4ca9ab1`)
  completed **10/12 successful**; the two macOS ARM jobs
  (`test (macos-15)` and `lifecycle (macos-15)`) were
  **cancelled without execution** — cancelled while queued,
  zero steps run — due to runner availability; **zero
  completed job failures** (the run's overall "failure"
  conclusion is the cancellations, not a failed job). C2 is
  accepted with that verification limitation: the macos-15
  test/lifecycle legs are unexecuted, not passed and not
  failed, and are not counted as verified surface.

### 7.2 Non-blocking findings and evidence limitations — preserved, not begun

From Hana's E1 §6.6 (source-inspection only; none
reproduced, none blocking) and §6.5:

- The disabled prompt core is derived by string replacement
  over the enabled core. It is guarded by the executor's
  no-NEED/no-fetch test across policies, so drift would fail
  loudly; maintenance note only.
- Editor blocked stand-in configs carry the default enabled
  capabilities. Sends refuse under them, so no turn can
  execute or log under the wrong capability; copying the
  profile's capabilities onto the stand-in would be safer
  symmetry.
- The non-session trace default `need_enabled = true` has no
  production caller outside Session; legacy classification
  is preserved by construction.
- CRLF profile files get `\n` on inserted/rescued lines;
  unrelated bytes are untouched. The accepted grammar is
  TOML 1.1-wide but editor-consistent.
- Warnings in the suite logs (including the record's
  `HostPromptKind`) blame-date to ≤2026-12-14, pre-C2.
- Evidence limitation: the two cancelled macos-15 CI legs
  (test and lifecycle) never executed; everything else in
  the brief was exercised. C1 isolation/binding and
  PG1–PG6 guarantees are carried forward — the C2 diff does
  not reach daemon, protocol or lifecycle code, and the
  full suites include their retained tests green.
- These stand as recorded in §6. None is begun, and none
  blocks C2's acceptance.

### 7.3 What follows

- `cli-daemon-g1` is **NOT merged into main**.
- **Roadmap — revised C3 direction (Jojo, 2026-12-15):**
  C3 is a **lightweight inline `/settings` and local
  slash-command handling in gev-editor**, replacing the
  previously proposed BIOS-style settings interface. The
  BIOS-style interface is superseded and will not be built.
  No C3 task file is created and no C3 work is begun here;
  C3 awaits its own task brief from Jojo. (This closure
  section is the live roadmap record for C3: no separate
  roadmap document in the repo carries the C-series
  direction.)
- PG7–PG10 remain in the daemon roadmap, none begun;
  gevh integration remains deferred until gevh is ready.

Status: **done — accepted by Jojo 2026-12-15, closed and
archived.**
