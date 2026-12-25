# ENGINEERING.md — invariants a new developer must not reverse

This document consolidates the engineering lessons of the rrg / gev
project: decisions that were paid for with real failures, and that a
plausible-looking "cleanup" or "convenience" change would silently
undo. It is organised by invariant, not by chronology. Evidence lives in `docs/archive/checkpoints/` and `tasks/archive/`;
each item names the enforcing code or tests. If you change
one of these behaviours, you are not refactoring — you are reopening a
closed incident, and the change needs the same level of justification
(and, per project discipline, the owner's explicit approval) as the
original fix.

The four packages: `rrg` (root, the outline CLI), `gev-ai` (`ai/`, the
AI engine library), `gev-editor` (`tui/`, the editor), and `gev`
(`cli/`, the lightweight CLI executable).

---

## Security & credentials

### A rejected selected provider blocks the send — never substitute another

- **Invariant:** If the *selected* provider's definition is rejected
  (invalid authentication definition), no request is transmitted to
  any endpoint. The block lifts only when the definition is repaired
  or the user explicitly selects another provider (name-scoped). There
  is no fallback to a built-in default or to any other provider.
- **Why:** Silent substitution sends the user's question — and
  potentially a credential — to an endpoint the user did not choose,
  and hides a broken configuration behind apparently working output.
- **Enforced by:** `SelectionBlock` on the resolved config
  (`ai/src/client.rs`, assembled in `AiProviders::selection_blocks` /
  `blocked_config`); the engine refuses in `Session::send` with
  `Refusal::SelectedProviderRejected` (`ai/src/session.rs`), so every
  host resolving through gev-ai gets the block. The CLI refuses in
  `prepare` (`cli/src/main.rs`). Tests:
  `a6d_fix_rejected_only_provider_blocks_instead_of_the_built_in_default`
  and `a6g_switch_to_a_blocked_provider_lifts_its_block_and_a_send_resolves`
  (`tui/src/app/tests.rs`); refusal assertions in `ai/tests/ai_session.rs`,
  `ai/tests/ai_stored.rs`, `ai/tests/ai_host_proof.rs`.

### Credentials are origin-bound through one shared parser

- **Invariant:** A stored credential is released only to the origin it
  was bound to at storage time. Both the provider's endpoint and the
  envelope's recorded origin are parsed by the *one* parser,
  `endpoint_origin`. A remote plain-HTTP endpoint is an
  `InsecureDestination` refusal; loopback HTTP is allowed. A value
  whose origin cannot be established is a mismatch, never a pass.
  Stored-auth HTTP requests are built with `max_redirects(0)`.
- **Why:** A re-pointed endpoint (hand-edited config, swapped
  `base_url`) must not be able to draw a credential stored for another
  origin, and a redirect must not carry a stored credential to a
  second host.
- **Enforced by:** `endpoint_origin` and `validate_stored_destination`
  in `ai/src/client.rs`, called once per request by `resolve_key_live`;
  `max_redirects(if stored_auth { 0 } else { 10 })` at both request
  builders in `ai/src/client.rs`. Tests: `e4_endpoint_origin_parses_and_normalizes`,
  `e4_endpoint_origin_loopback_classification` (`ai/src/client.rs`).

### Plaintext storage requires explicit consent as a required API parameter

- **Invariant:** Storing a credential in the plaintext file backend
  happens only with `PlaintextConsent::Approved` passed by the caller.
  Consent is a required parameter of the setup/store API — it cannot
  be defaulted, and a value in the user's own config file is *not* a
  substitute for it. An unrecognised `storage`/`backend` policy value
  is an explicit `PolicyError` at parse, resolution and setup — never
  a silent choice of `file`, never a silent downgrade.
- **Why:** Plaintext-at-rest is a security posture the user must
  actively choose at the moment of the write; inferring it from config
  text would let a hand edit (or a generated config) quietly weaken
  storage.
- **Enforced by:** `ai/src/gevcard/policy.rs` (`PlaintextConsent`,
  `parse_policy`, `GevcardPolicy::effective_backend`). Tests:
  `setup_auto_never_lands_on_file_without_consent`,
  `setup_explicit_file_requires_consent`,
  `policy_unrecognized_storage_is_an_explicit_error`,
  `policy_unrecognized_backend_is_an_explicit_error`,
  `setup_unrecognized_policy_stores_nothing_and_writes_nothing`
  (all in `ai/src/gevcard/policy.rs`).

### Failure classes stay distinct; only genuine absence prompts for a key

- **Invariant:** Credential resolution reports distinct classes —
  absent, store-unavailable, denied, cancelled, integrity, origin
  mismatch, insecure destination, rejected auth, network failure —
  and they are never folded into one another. **Only** a genuinely
  absent credential (including "no backend chosen yet" under `auto`,
  where nothing has ever been stored) opens the key prompt. Every
  other class is reported as itself and never re-prompts. An
  env-missing provider is *offered* an explicit conversion to Stored
  (through the provider edit form); it is never converted
  automatically. A `none`-auth provider never prompts.
- **Why:** Re-prompting on, say, an origin mismatch would let a user
  "fix" a security refusal by typing the key again — training exactly
  the wrong reflex and masking the real problem. Folding classes
  (an earlier interim design folded integrity into unavailable) hides
  corruption behind a transient-looking error.
- **Enforced by:** the `KeyResolution` enum and `resolve_method` /
  `resolve_key_live` in `ai/src/client.rs`; `refusal_for` mapping to
  the distinct `Refusal` classes in `ai/src/session.rs`. Editor:
  `Model::ai_maybe_prompt_credential` (`tui/src/app/ai_panel.rs`) —
  only `KeyResolution::CredentialAbsent` opens the credential form;
  every other arm posts a notice ending "no key was requested". CLI:
  the provider-driven key gate in `prepare` (`cli/src/main.rs`), whose
  `Missing` (env) arm prints the refusal and the explicit-conversion
  route instead of prompting.

### No silent migration of a provider's auth method; CLI adds are always Stored

- **Invariant:** Nothing ever changes a provider's auth method as a
  side effect. A provider added from the CLI is always `Stored` auth
  with a generated credential id, and the CLI add flow asks **no**
  auth-type question at all. `gev model key` refuses env providers
  rather than converting them.
- **Why:** An auth method is part of the provider's security
  definition (it is one of the six freshness-gate fields, below).
  Quietly moving a provider from env to stored (or back) changes
  where its secret lives without the user deciding that.
- **Enforced by:** `model_add` and `first_run` in `cli/src/main.rs`
  (both construct `AuthMethod::Stored` directly); tests
  `a8e_followup_add_asks_for_a_key_and_never_for_an_auth_type`,
  `a8e_followup_first_run_never_asks_an_auth_type_either`,
  `a8e_model_key_refuses_env_providers_and_non_terminals`
  (`cli/src/main.rs`).

### Credential deletion is reference-checked; provider removal discloses the credential's fate

- **Invariant:** Deleting a stored credential that any provider still
  references is refused, naming the referrers. Removing a provider
  never silently deletes its credential: the outcome reports the
  credential's fate (still referenced by another provider /
  orphaned and left in the store / not applicable). An orphaned
  credential stays in the store until explicitly deleted.
- **Why:** Two providers can share one credential id. Deleting it
  under one provider would break the other invisibly; conversely,
  silently deleting on provider removal destroys a secret the user
  may still want.
- **Enforced by:** `delete_stored_credential` returning
  `CredentialDeleteOutcome::StillReferenced { by }`, and
  `credential_fate` / `CredentialFate` in `ai/src/manage.rs`. Tests in
  `ai/src/manage.rs` assert the refusal, name the surviving referrer,
  and assert the credential survives a refused deletion.

### The Windows blob limit is a size condition, not corruption

- **Invariant:** Windows Credential Manager caps a credential blob at
  **2,560 bytes** (`CRED_MAX_CREDENTIAL_BLOB_SIZE`). An envelope that
  exceeds it is reported as a size-limit condition — a distinct class
  from damaged/untrustworthy data. Never "repair", reclassify, or
  retry it as corruption.
- **Why:** Treating oversize as corruption invites destructive
  recovery paths against perfectly valid data, and misdiagnoses a
  hard platform limit as data loss.
- **Enforced by:** `WINDOWS_CREDENTIAL_BLOB_LIMIT` and
  `exceeds_windows_blob_limit` in `ai/src/gevcard/keyring.rs`,
  measuring the encoded envelope. Test:
  `exceeds_windows_blob_limit_measures_the_encoded_envelope`
  (`ai/src/gevcard/keyring.rs`).

### Credential ids are generated, never user-invented

- **Invariant:** Stored credential ids are generated internally:
  the provider name's slug plus `-main`, collision-suffixed
  (`-main-2`, `-main-3`, …) against every id referenced in either
  `ai.toml` or `state.toml`. Users never type or choose an id.
- **Why:** User-chosen ids collide, get reused across providers, and
  leak into UI as if they were meaningful names. Generation makes
  collisions a solved mechanical problem (see also the no-reset
  invariant: a stale id in the OS store is exactly why generated ids
  must be collision-checked against configuration, and why a "clean
  slate" must clear the OS store — see Product invariants).
- **Enforced by:** `credential_id_slug` and `generate_credential_id`
  in `ai/src/manage.rs`. Test:
  `a6g_completion_generated_credential_id_slugs_and_suffixes`
  (`ai/src/manage.rs`).

### The request body must not carry OpenRouter's `usage` extension

- **Invariant:** No request body, to any provider, includes the
  top-level `"usage": {"include": true}` field. The standard
  `"stream_options": {"include_usage": true}` **is** still sent.
  OpenRouter returns usage and cost without the extension field.
- **Why / what failed:** The extension was originally sent to every
  provider. Groq rejected chat requests with HTTP 400
  ("property 'usage' is unsupported" — Hana's repro, 2026-12-08).
  A host gate (send it only to OpenRouter hosts) was tried first;
  the owner's live test then proved OpenRouter returns usage+cost
  without the field, so the gate was retired and the field dropped
  for **all** providers. Do not re-add it "for OpenRouter" and do
  not re-add the host gate.
- **Enforced by:** `build_request_body` in `ai/src/client.rs` (the
  doc comment on it records the whole history). Tests:
  `request_body_omits_usage_for_openrouter_hosts_too`,
  `request_body_omits_usage_for_non_openrouter_hosts`,
  `test_connection_chat_step_sends_no_usage_off_openrouter`
  (`ai/src/client.rs`) — each also pins that
  `stream_options.include_usage` is still `true`.

### Research logs never contain the key

- **Invariant:** A resolved key is handed to the AI research logger
  for one purpose only: scrubbing. Every event line and payload is
  scrubbed (`[redacted]`, with redaction accounting) before writing.
  Hosts register the key with the logger at attach time. Embedded
  asks record by default with effective SHELL. Leading `--log`
  requests CLI recording regardless of capability. Recording never
  changes what is sent.
- **Why:** The log captures questions, documents and payloads — a
  key pasted into a question, or echoed in a payload, must not land
  on disk in clear text.
- **Enforced by:** `AiLogger::add_secret` and the scrub path in
  `ai/src/ailog.rs`; both hosts call `add_secret` when attaching a
  logger (editor panel and `cli/src/recording.rs`).
  Canary-verified end to end (A8g): tests
  `a8g_log_redaction_verified_across_ask_document_and_model_flows`
  (`cli/tests/cli_ask.rs`) and
  `a8g_logger_redacts_the_key_from_events_and_payloads`
  (`ai/tests/ai_session.rs`) byte-search whole logs for a seeded
  canary credential and require the `[redacted]` markers to be
  present (proving the scrub acted, not merely that nothing leaked).

---

## Persistence & concurrency

### One `state.toml`, two owners, one transaction machinery

- **Invariant:** Editor viewer keys (`preset`, `compact`, `comments`)
  and gev-ai's four AI keys (`ai_provider`, `ai_models`,
  `ai_providers`, `ai_blocked`) live in the *same* `state.toml`,
  written through the *one* locked transaction implementation in
  gev-ai. Neither owner can name the other's keys in an op; unknown
  keys (including the other owner's) are carried through every
  rewrite. A write re-reads the file inside the lock and applies
  only the caller's field-level ops to the fresh contents, then
  replaces the file atomically. Malformed contents are backed up
  first (the backup must succeed) and the recovery is disclosed
  through the commit — never silently discarded.
- **Why:** Two transaction implementations over one file is a
  lost-update machine. The ownership split by op type makes
  cross-owner clobbering unrepresentable rather than merely
  unlikely.
- **Enforced by:** `ai/src/statefile.rs` (`StateContents`, `OpApply`,
  `transact_ops` / `transact`, `StateCommit`) over `ai/src/persist.rs`;
  the AI owner is `ai/src/aistate.rs`, the viewer owner is
  `tui/src/state.rs`.

### Commit-fold adoption is per-op, at actual granularity — in both folds

- **Invariant:** When a committed transaction is folded back into a
  process's "known" state, the fold adopts **only the fields the
  committed ops named, at the ops' granularity** (a `SetAiModel` op
  adopts that one provider's model-map entry — not the map, not the
  pick). This holds for the AI fold (`note_ai_commit`) and the
  viewer fold (`note_state_commit`) alike. "Known" is a per-field
  reconciliation basis, not a snapshot of the file.
- **Why / what failed:** The original wholesale fold was *proven* to
  corrupt state: process A's commit snapshot contained process B's
  concurrently-added provider and B's pick; adopting the snapshot
  wholesale made A's next diff treat B's values as A's own basis —
  deleting B's provider and reverting B's pick on A's exit flush.
  The same artefact was demonstrated on the viewer fold (a foreign
  `compact = true` adopted by an unrelated theme-cycle commit).
- **Enforced by:** `note_ai_commit` / `note_state_commit` in
  `tui/src/app/prefs.rs` (op list threaded from `flush_state`, the
  only caller); the warning on `StateCommit` in
  `ai/src/statefile.rs`. Regression tests (`tui/src/app/tests.rs`):
  `a7f1_foreign_fallback_provider_survives_an_unrelated_pick_and_exit_flush`,
  `a7f1_foreign_pick_survives_an_unrelated_model_override`,
  `a7f1_foreign_compact_survives_an_unrelated_theme_cycle`,
  `a7f1_genuine_unlanded_intent_survives_an_intervening_foreign_commit`,
  `a7f1_first_write_from_no_state_file`,
  `a7f1_partially_populated_state_file`.

### Reload-and-reconcile at panel open (closes the cross-process window W1)

- **Invariant:** When the editor's AI panel opens, the held AI slice
  is reloaded and reconciled against disk before use, under the
  safeguards: landed state is never re-applied as intent (S1);
  removals and blocks in the fresh state are adopted (S2); a state
  file that cannot be read reliably fails **closed** — the stale
  slice is kept untouched, a blocked stand-in is installed, and
  sending is refused until a successful reconcile (S3); unlanded
  local intent (pick / model overrides) is re-applied onto the
  adopted slice, and only that intent (S5).
- **Why:** Without it, a panel opened before another process changed
  providers would resolve, display and send against a configuration
  that no longer exists.
- **Enforced by:** `Model::ai_reconcile_state_at_open` and
  `ai_reload_state` in `tui/src/app/ai_panel.rs`; the checked loader
  `aistate::load_from_path_checked` (`ai/src/aistate.rs`) is the one
  shared definition of "read reliably" (the CLI's `prepare` uses it
  too). Tests (`tui/src/app/tests.rs`):
  `a7f2_reopen_adopts_a_state_defined_providers_removal_and_block`,
  `a7f2_reopen_adopts_the_block_on_a_promoted_twin`,
  `a7f2_reopen_preserves_unlanded_intent_and_adopts_foreign_changes`.

### Dispatch freshness: refuse changes to the selected profile, provider or effective capabilities

- **Invariant:** Immediately before dispatch — in the editor at the
  top of every `ai_send`, in the CLI between setup and dispatch —
  the installed config is compared against a fresh re-resolution on
  eight categories: profile identity, provider blocked, provider
  identity, full endpoint (origin and path), authentication method,
  credential reference, model, and effective capabilities (`shell`).
  **Any** difference refuses the send before transmission
  and names the change. A model-only or capability-only change also
  refuses. The fresh values are never silently adopted for the
  refused turn (the editor lands them for the *next* send through
  the ordinary reconcile). An unreadable state file fails the gate
  closed. A freshness refusal never opens the key prompt.
- **Why:** Resolution can be minutes old by dispatch time (key
  entry, model discovery). Sending under a stale endpoint/auth/model
  is exactly the substitution failure the blocked-provider rule
  forbids, one level down.
- **Accepted non-guarantees (do not "fix"):** a change landing
  between the check and the request reaching the wire, and a change
  landing mid-turn (shell redispatches reuse the turn-start-verified
  config; the next turn catches it). Closing these would require
  holding configuration frozen across processes — refused by design,
  not overlooked. The comparison is field-scoped; it does not compare
  prompt/policy contents or unrelated providers.
- **Enforced by:** `freshness_change` / `FreshnessChange` in
  `ai/src/client/config.rs`; editor gate `Model::ai_freshness_gate`
  (`tui/src/app/ai_panel/config.rs`); CLI gate `verify_fresh_before_dispatch`
  with `freshness_change_text` (`cli/src/prepare.rs`). Tests:
  `a8d_freshness_change_classifies_each_security_field` and
  `se1_f_freshness_change_classifies_capability_changes`
  (`ai/src/client/tests.rs`); `a8d_send_refuses_when_the_provider_was_removed_and_blocked`,
  `a8d_send_refuses_when_the_selection_moved_to_another_provider`,
  `a8d_send_refuses_when_the_endpoint_path_changed`,
  `a8d_send_refuses_when_the_auth_method_changed`,
  `a8d_send_refuses_when_the_credential_reference_changed`,
  `a8d_send_refuses_when_the_model_changed`,
  `a8d_send_proceeds_when_only_an_unrelated_provider_changed`,
  `a8d_send_fails_closed_when_the_state_file_becomes_unreadable`
  (`tui/src/app/tests/provider_state.rs`);
  `se1_f_editor_freshness_gate_refuses_capability_change_without_dispatch`
  (`tui/src/app/tests/provider_config.rs`);
  `se1_f_predispatch_refuses_capability_change_after_prepare_with_zero_requests`
  (`cli/src/tests.rs`).

---

## AI interaction contracts

### Local NEED retrieval is retired

- **Invariant:** The model does not request follow-up chunks of the
  file: the old plain-text `NEED:` protocol is not parsed or
  dispatched, and a reply containing NEED-shaped text is ordinary
  answer content. Context is assembled from the turn's initial
  snapshot (or conversation history for follow-ups). Legacy SHELL
  delimiters are ordinary text in answers, reasoning and command output.
- **Why:** NT1 removes the dedicated NEED machinery before native
  tool calling lands; keeping no parser or fetch adapter prevents
  retired syntax from claiming answer material or reopening local
  reads.
- **Enforced by:** `ai/src/session.rs` (no fetch rounds or NEED
  dispositions), `ai/src/context.rs` (no NEED prompt instructions or
  fetch promises), and the inert-NEED regression tests in
  `ai/tests/ai_session.rs`, `ai/tests/se1_shell.rs`,
  `cli/tests/cli_pipes.rs` and `tui/src/app/tests/ai_chat.rs`.

### Native SHELL batches commit as complete exchanges

- An eligible embedded ask advertises one `shell` function on the committed
  provider route. Session admits calls only after the response passes native
  SSE validation. An unsolicited tool call on a tool-free request fails the
  request.
- Session stages calls by provider index and admits one execution at a time.
  Each slot settles independently. The custody fence blocks further execution
  when ownership is unresolved. Session commits one assistant message followed
  by its correlated tool results and issues one follow-up for the drained batch.
  Turn cancellation retires active custody and discards the staged exchange.
- Per-process limits and the input warning remain in force. A hard request-size
  bound protects provider context across complete exchanges. Native history
  requires the original endpoint and model with SHELL enabled.
- Both recording paths identify the native protocol, originating request,
  provider call, local invocation, terminal slot outcome and follow-up message
  position. The request sidecar captures earlier exchanges as replay context.

### The CLI ask system prompt is dedicated and blank; the editor's never leaks into it

- **Invariant:** A CLI ask sends the CLI's own system prompt, whose
  content is **empty**: the wire carries
  `{"content":"","role":"system"}`. The editor never sets that
  prompt and dispatches through the engine's own system content
  byte-identically. Hosts must not smuggle viewer/protocol text
  into the CLI prompt.
- **Why:** A document-free question needs no system instructions,
  and a blank prompt is the honest starting point; quietly reusing
  the editor's document-protocol core would put viewer/editor text on
  the wire for a host that has no viewer.
- **Enforced by:** `CLI_SYSTEM_PROMPT` (`cli/src/main.rs`), handed
  to the session through `Session::set_system_prompt`
  (`ai/src/session.rs`) — the host-prompt substitution seam, which
  the editor does not use. Wire pin:
  `the_wire_carries_the_cli_system_prompt_not_the_editors`
  (`cli/tests/cli_ask.rs`) asserts the empty system message and the
  absence of editor prompt text in the body.

### Production transport honours proxy environment variables; stripping is tests-only

- **Invariant:** The production HTTP transport honours
  `HTTP_PROXY` / `HTTPS_PROXY` (ureq's environment configuration).
  Proxy variables are scrubbed **only inside test fixtures**, so a
  developer machine's ambient proxy cannot redirect stub traffic.
  Never add proxy stripping, ignoring, or hard-coding to production
  code to make a test pass.
- **Why / what was proven:** The owner's two-terminal Windows
  experiment settled that production honouring the environment is
  the correct, expected behaviour; the earlier suspicion that the
  transport ignored proxies was a test-environment artefact.
- **Enforced by:** `scrub_proxy_env` exists only in test code
  (`ai/src/client.rs` tests, `ai/tests/ai_client.rs` and the other
  stub fixtures, each commented "Production proxy support is
  untouched"); there is no proxy handling in the production
  transport path to remove.

### A8i proposal extraction: exactly one complete fenced block, written only into the selected range

- **Invariant:** An AI edit proposal is landable only when the
  reply — after think-tag stripping — contains **exactly one**
  complete fenced block with real content. Prose around that one
  block is fine (real models answer in chat shape). Zero blocks, two
  or more blocks, and an all-whitespace block land nothing silently;
  an unclosed fence and an empty block land nothing but are *named*
  in the panel. The landing splices the block over **exactly the
  selected range**, inside its section's editable lines, through the
  ordinary undoable edit path (`EditState::replace_lines`) — the
  model never writes the file; only the user's Ctrl+S does, under
  the hash guard. Multi-site edits are out of scope: the model may
  only *flag* out-of-range consequences (the span check warns when a
  landed block looks wider than the selection); it may not edit
  them. A clean proposal auto-lands in the edit buffer on reply
  completion (unless the user is already typing a follow-up);
  landing re-validates that the selected lines still match the
  snapshot the answer was computed against, and refuses on mismatch.
- **Why:** gev never guesses which of two blocks is the replacement,
  and an empty block is a model failure, not a deletion request.
  The write fence is the safety property of the whole feature;
  relaxing extraction was safe precisely because the landing only
  ever consumes the block's own lines — prose cannot become file
  content.
- **Enforced by:** `extract_proposal` / `ProposalExtraction`,
  `EDIT_PROTOCOL_NOTE`, `proposal_overlaps_neighbours` and
  `Model::ai_apply_draft` in `tui/src/app/ai_panel.rs`. Tests
  (`tui/src/app/tests.rs`):
  `a8i_fenced_reply_auto_lands_the_draft_and_splices_the_selection`,
  `a8i_think_block_before_the_fence_still_extracts`,
  `a8i_unclosed_fence_names_the_failure_and_offers_nothing`.

### The `-c` cleaner: strip think blocks first; empty is a named failure; the command is never executed

- **Invariant:** `gev -c` cleans a model reply by stripping think
  blocks **before** fence extraction/trimming. A reply that cleans
  to empty fails with exactly `gev: the model returned no command`
  (exit 1, nothing printed, nothing copied). The generated command
  is printed (and copied where the platform mechanism confirms) —
  it is **never executed** by gev.
- **Why:** Reasoning text leaked into the reply must not reach the
  user's shell, and a reasoning-only reply is a model failure with a
  name, not an empty command. Automatic execution was rejected
  outright by the owner; the user's shell, the user's keystroke.
- **Enforced by:** `strip_think_blocks` and `clean_command_output`
  in `cli/src/main.rs`; the named failure in `emit_command`. Tests:
  `command_output_cleaning_strips_think_blocks`,
  `command_output_cleaning_strips_one_fence` (`cli/src/main.rs`);
  `the_generated_command_is_never_executed`
  (`cli/tests/cli_command.rs`).

### Model capabilities are rendered only as reported, never inferred

- **Invariant:** Model lists (CLI picker and editor dropdown alike)
  annotate a model with context length / vision / tools **only**
  when the provider's discovery response reported them, rendered by
  one shared formatter in gev-ai (e.g. `128k ctx · vision · tools`).
  Nothing is guessed from the model name or family.
- **Why:** An inferred "vision" badge that is wrong sends users
  down a failing path and misstates a provider's offer; a reported
  capability is a fact, an inferred one is a rumour.
- **Enforced by:** `ModelInfo::capability_annotation` in
  `ai/src/client.rs`, used by both hosts. Test:
  `capability_annotation_renders_only_what_was_reported`
  (`ai/src/client.rs`).

---

## Documents & subprocesses

### One snapshot per document turn (A8f)

- **Invariant:** For a `--file` (or piped) document, gev reads the
  bytes **exactly once** into an invocation-owned snapshot. The
  snapshot bytes are written to a private temp file and **rrg runs
  on that temp file**; context products are built from the same
  snapshot bytes in-process. The original path is never re-read
  during the turn, so a file changing on disk mid-turn cannot leak
  into the turn. A hash
  alone was **not** accepted as identity — identity is same bytes by
  construction. rrg's reported `hash` and `total_lines` are
  contract-checked against the snapshot; a mismatch is the
  *malformed* class.
- **Why:** Hash-only identity would let rrg outline one version of
  the file while context assembly uses another, and section line
  ranges from two different texts are one coordinate system only if
  the bytes are the same bytes.
- **Enforced by:** `build_file_document`, `write_snapshot_temp` /
  `SnapshotTemp`, `run_rrg_outline`, `SnapshotDoc` in
  `cli/src/document.rs`.

### Three rrg failure classes, three wordings, one degradation

- **Invariant:** rrg failing to help has exactly three classes —
  **missing** (not found beside gev or on PATH), **execution
  failure** (could not run / non-zero exit, including snapshot-temp
  failure), and **malformed** (output unparsable, or hash /
  total-lines mismatch). Each degrades to asking with the plain
  document, each with its **own** stderr wording naming the class.
  None of them aborts the ask; none is silently upgraded to
  structure.
- **Why:** "rrg didn't work" is not one fact. Missing is an install
  question, execution failure is an environment question, malformed
  is a contract question — the wording is the diagnostic.
- **Enforced by:** the `RrgOutcome` enum and the three note texts in
  `build_file_document` (`cli/src/main.rs`); the piped-input and
  non-source paths never invoke rrg at all
  (`a_non_source_file_never_invokes_rrg`, `cli/tests/cli_pipes.rs`).

### Subprocess delegation uses argv and preserves child status

- **Invariant** · `gev open` and `gev new` use the same registered
  executable lookup and argv launcher as `gev ext run`. The launcher
  inherits the working directory and stdio, waits, and propagates the
  status, using `128 + signal` on Unix when applicable. Shell interpretation
  is prohibited. `rrg` remains an independent subprocess with sibling-first,
  then ordered PATH discovery and snapshot-specific I/O.
- **Why** · Native argument and status forwarding preserves paths with
  spaces and metacharacters and keeps terminal behavior and scripting intact.
- **Enforced by** · `cli/src/extensions.rs` and `locate_rrg_from`
  in `cli/src/main.rs`. Tests
  (`cli/tests/cli_delegate.rs`):
  `open_forwards_argv_verbatim_including_spaces`,
  `registered_editor_wins_over_sibling_and_path`,
  `editor_bindings_keep_a_restricted_installation_restricted`,
  `exit_codes_propagate_exactly`,
  `the_cli_source_never_invokes_a_shell` (a source-level pin).
  
  - **Subprocess I/O:** Replacing `Command::output()` with `spawn()` and `wait_with_output()` must preserve the implicit stdio configuration explicitly. rrg uses null stdin and separate piped stdout/stderr; extension delegation inherits stdio. `wait_with_output()` does not establish capture retroactively. SE2-H3b-M-R1 demonstrated that losing these settings leaks outline JSON into CLI stdout and silently breaks document structural outlines.


### Darwin extension staging and launch

- Darwin shares Linux's descriptor-relative source walk, private directories
  and close-on-exec registry lock. `renameatx_np(RENAME_EXCL)` makes publication
  atomic even against a writer outside the advisory lock. The macOS 15
  runners also refused a case-folded destination collision. Registry lookup,
  removal and alias routing require the exact directory-entry spelling on
  macOS, where a lowercase path can otherwise resolve an uppercase entry.
- System aliases such as `/var` and `/tmp` are symlinks. The production checks
  reject linked ancestors. Native tests resolve the system temp directory
  before creating isolated homes and sources.
- Absolute `posix_spawn` rejects malformed Mach-O but honors a shebang.
  Preflight requires a thin 64-bit Mach-O executable or a universal binary
  with a matching executable slice. The OS loader checks the rest at spawn.
  Staging copies xattrs through open descriptors to preserve quarantine.
- [The native probe](../scripts/probe-extension-macos.py) covers the Darwin
  APIs. The CLI lifecycle tests cover the managed paths and removal while
  a child runs.

### Piped stdin is document/context — never prompt or credential input

- **Invariant** · The AI route uses piped stdin for question or
  document content. Extension routes hand stdin to the child untouched.
  Interactive setup and credential prompts run only
  behind the both-terminals check (`TerminalPrompt::interactive`:
  stdin **and** stderr are terminals); with a pipe attached, setup
  refuses by name instead of reading the pipe.
- **Why:** `cat file | gev "question"` must not be able to type the
  user's API key, confirm a consent prompt, or answer any dialogue
  with document bytes.
- **Enforced by:** `collect_piped_stdin` (verb routes never read
  stdin; the piped text is passed in as data) and the `Prompt` seam
  in `cli/src/main.rs`. Test: `piped_content_is_never_a_prompt_answer`
  (`cli/tests/cli_pipes.rs`).

### gev (the CLI) stays lightweight

- **Invariant:** The `gev` executable depends on gev-ai only. Its
  resolved dependency closure — and gev-ai's — must never contain
  rrg, the editor package, tree-sitter, the `ratatui` facade,
  `ratatui-widgets`, or syntect (gev-ai also forbids crossterm and
  every ratatui-family crate, without exception). gev-cli's approved
  exceptions are crossterm itself, for masked key entry, and — since
  Jojo's 2026-12-11 session-wall decision (route 4) —
  `ratatui-core` and `ratatui-crossterm`, the split crates the
  facade itself is built from, so a wall widget written once
  against ratatui-core can render in both binaries. gev links no
  part of rrg; structure comes from the rrg *subprocess* (above).
- **Why** · The core runs on its own. Keeping the editor stack in the
  extension keeps the CLI binary small and the two releases independent.
  The ratatui-core allowance was measured before it was granted
  (scratch probe, 2026-12-11, A8A1 method): linking both split
  crates added 27 crates to the closure and 89,288 bytes (+0.83%)
  to the Linux release binary — little against this invariant's
  reason — and the facade's re-exports make the editor's and the
  CLI's widget types identical, not copies.
- **Enforced by:** the CI boundary steps in
  `.github/workflows/test.yml`: `cargo tree` for `gev-ai` and for
  `gev-cli` is grepped against the forbidden set, and a `cargo tree`
  failure aborts the step (`set -euo pipefail`) rather than being
  masked into a pass.

---

## Shell execution invariants

Shell execution is implemented as a replaceable executor under the shared
custody registry. Eligible ordinary embedded CLI asks attach the executor
when the effective profile explicitly enables the `shell` capability.
The capability defaults off. SE2-H host safety has
independent H-E3 acceptance (evaluated at `8142087`), with the later
PowerShell 7 UTF-8 transport correction on the current baseline; neither
acceptance nor that correction enables a host. The detailed SE3-A
admission design is in the [SE3-A implementation plan](SE3-A-IMPLEMENTATION-PLAN.md);
archived acceptance records remain the evidence.

### Current executor ownership and custody

- **Session ownership.** At the current code level, Session mints the
  dispatch identity and holds at most one `ShellExecutor`, absent by
  default. The profile `shell` capability defaults off. SE3-B1 dispatches authorized
  requests directly when the host supplies an executor and scope.
  Session exposes read-only request and dispatch observations without
  a per-command decision API.
- **Retirement.** Session prearms a one-shot custody waiter before starting
  a shell worker. Normal polling takes only a finished worker; reset, cancel
  and Drop signal and transfer the same pinned handle instead. The waiter
  joins once, publishes a content-free terminal summary, and exits after one
  registry recovery pass. Later refresh is caller-driven. A last-observer
  transfer is indexed weakly until publication; irrecoverable handoff or
  otherwise unowned, unconfirmed evidence is held for process lifetime. The
  private embedded owner fences reuse on both Session retirement and the
  independent authority/resource views. The CLI closes the process owner
  once at the end of the ask.
- **Shared custody model.** Platform backends supervise under the one
  custody model in `ai/src/exec/custody.rs`. Capacity is reserved
  before native acquisition, and one ownership charge follows each
  dispatch through recovery, retention and abandonment. Exceptional
  retained owners are separately accounted for, and retained ownership
  stays visible until safe disposal. Acknowledgment, report eviction,
  an empty `outstanding()` view, a returned result or a lost lookup
  never establish release; unresolved custody and ownership loss stay
  charged. Abandonment is explicit and recorded, never automatic.
  Existing capacity and report limits and the lock order
  (`registry map -> entry state -> retention`, with no backend hook,
  logging, I/O, native call or foreign callback under registry locks;
  `CustodyDeposit` drop stays map -> entry) remain in force.
- **Recovery.** The registry reclaimer recovers retained or quarantined
  ownership without inventing proof; ownership loss cannot guarantee
  containment. Acknowledgment is restricted to barrier-releasing
  phases and cannot make an unresolved report evictable.

### Platform backends

- **Unix.** `ai/src/exec/unix.rs` supplies the process-group supervisor
  and `ai/src/exec/unix_shell.rs` the `UnixShellExecutor` over the
  accepted session/group, signal reset, stdio, cwd, stdin-EOF and
  merged-output contract. Lifecycle, cancellation, timeout, descriptor
  isolation, cleanup and custody guarantees remain in force.
- **Windows.** `ai/src/exec/windows.rs` supplies process/Job Object
  supervision, the overlapped reader and combined settlement;
  `windows/transport.rs` supplies shell resolution and transport, with
  a concrete `WindowsShellExecutor` facade. Private modules are
  `handle`, `lease`, `registry`, `acquisition`, `native`, `resources`,
  `spec` and `supervision`, plus `resolution`, `encoding` and `executor`
  under `windows/transport/`; the root is crate-visible as
  `exec::windows` and publicly re-exported on Windows as
  `exec::windows_shell` and `exec::WindowsShellExecutor`. The
  PowerShell 7 transport establishes BOM-free UTF-8 console output so
  captured stdout/stderr stay UTF-8 under legacy console code pages.
- **Windows registry anchoring.** The Windows ownership registry is
  anchored for the process lifetime: recreating a facade cannot reset
  the budget, and shutdown is a process-exit operation, never
  per-session teardown. Embedded executor shutdown remains
  process-terminal. Production host enablement additionally requires
  host lifecycle integration and host-wide reverse-inheritance
  protection on Windows.

### Windows resource admission and Job Object limits

- **Measurement and admission.** Windows dispatch measures exact
  system commit once before custody reservation and process creation,
  and fails closed without a custody charge when measurement or
  admission is unusable. It sizes one fixed internal policy value
  using the owner-approved initial defaults (no profile or
  configuration surface): active-process 256, 1 GiB available-commit
  floor, 50% job-commit ceiling, 16 GiB cap, no lower clamp. Measured
  headroom is advisory rather than reserved capacity; custody capacity
  remains an ownership bound, not total system-resource consumption;
  the job ceiling is per execution and does not reserve or sum across
  jobs.
- **Job Object limits.** The exact sized active-process and aggregate
  job-commit limits are computed from that snapshot and submitted to
  the private Job Object before process creation, assignment and
  resume, beside `KILL_ON_JOB_CLOSE`. `JobMemoryLimit` readback and
  enforcement are page-granular, so the effective limit rounds an
  odd-page submitted byte value down to the measured page size while
  the sized submission remains exact. Installation failure fails
  closed through the existing no-process cleanup/custody path, and
  retained leases keep their configured limits until disposal.
- **Membership limit.** The process limit is enforced by native
  process creation, not as an absolute total-membership guarantee:
  system-created infrastructure can push observed membership above the
  limit, while all associated processes remain subject to job
  accounting, termination, settlement and custody. Hidden-console
  infrastructure remains a normal job member with no exemption.
  Future user-configurable resource policies remain deferred.

### Unix lifecycle, accepted limitations and macOS proof

- **Accepted Unix resource limitations.** Initial host integration on
  Linux/macOS has no equivalent process-count limits, memory limits or
  resource admission checks, and makes no claim of Windows-equivalent
  containment. Existing lifecycle, cancellation, timeout, descriptor
  isolation and custody guarantees remain in force. Unix resource
  protection (including monitor-and-kill) is deferred to research
  without a commitment.
- **macOS descriptor proof and fail-closed cases.** The macOS
  descriptor proof depends on XNU allocated-slot (`fd_nfiles`)
  semantics. Descriptor tables above 65,536 slots, hosts unable to
  spare two transient pipe descriptors, or a signal interrupting the
  child's single bound read fail closed and may refuse execution.
  Descriptor isolation remains executor-scoped; host-wide isolation
  remains a host-enablement gate.
- **Test-support fault-hook isolation.** Test-support fault hooks remain
  process-global atomics isolated by the feature gate and production
  compile check; production builds must compile without them.
- **Deferred terminal compatibility testing.** Physical Ctrl+Break
  keyboard routing and separate Windows Console Host versus Windows
  Terminal as default terminal remain deferred; generated Ctrl+Break
  API evidence does not establish either.

### SE3 host-enablement obligations

- **Single-execution admission.** Before any host attaches an executor,
  SE3 must enforce one live execution across the embedded host,
  including unresolved and retained custody (including hidden and
  evicted charged rows, and rows hidden from `outstanding()` or
  evicted reports), with admission exclusion atomic with reservation
  rather than snapshot-then-reserve. Future concurrent hosts need
  aggregate policy across jobs. The detailed design is in the
  [SE3-A implementation plan](SE3-A-IMPLEMENTATION-PLAN.md).
- **Retention, shutdown and exit reporting.** Host wiring must retain
  the concrete executor for `resources()`, call bounded executor
  shutdown explicitly on every relevant process exit path without
  per-session Windows shutdown or automatic abandonment, surface
  unresolved custody with exit code 3 taking precedence over answer
  outcomes, bound report size while accounting for blocking stderr/log
  I/O, and test `Drained` and `Outstanding` separately.
- **Launch-path coverage and deferred launch work.** Before attachment,
  recheck and cover every first-party and dependency launch path
  (including prompt/resize `tput`, credential keyring `unixexec` and
  dispatch/refusal sites) with the required gate or restricted Windows
  launch. Host-wide reverse-inheritance protection on Windows remains
  required. Deferred launch work remains for daemon self-start forward
  descriptor exclusion, macOS spawn-gate participation including `ps`,
  Windows detached launch safety, the separate concurrent daemon
  log-open refusal investigation, editor Git's own host gate, and
  general Unix extension forward hardening.

### SE3 capability policy, freshness, logging and verification

- **Authorization policy.** SE3 policy is that explicit effective
  `SHELL` capability authorizes autonomous execution, with no
  per-command consent, approval cards, confirmation prompts or approval
  APIs. SE3-B1 removed the approval-specific interfaces.
  Interactive-terminal consent is not required. Independently
  necessary host safety requirements remain. Daemon and editor shell
  execution remain refused during SE3.
- **Freshness and cancellation.** The embedded CLI preserves SE1-F acceptance
  and capability freshness (pinned prepared request, cwd and
  executable recheck, effective capability comparison at the dispatch
  boundary and committed-turn capability snapshot), Ctrl+C bridging
  and cancellation, and generation-only `gev -c` (never executes a
  generated command).
- **Logging defaults and overrides.** The embedded CLI resolves the
  default from effective SHELL before Session creation. Non-shell
  asks and command generation default to off. Daemon asks use the
  leading `--log` opt-in, and the editor uses an explicit destination.
  Nonblank `GEV_AI_LOG_DIR` overrides `ai.toml` `log_dir`. An explicit
  empty `log_dir` disables recording when there is no winning override.
- **Recording, redaction, spill and degradation.** SE3 will complete
  SE0 A7–A11 execution-start, execution-end and attempt recording,
  redaction, the 8 MiB spill bound or compliant omission, aggregate
  quotas, disk and slow-sink degradation, platform tests and
  real-provider smoke. Artifact quotas, spill limits and disk-failure
  degradation remain distinct from H4 commit admission.

---

## Windows & testing discipline

### HTTP test fixtures use blocking sockets — always

- **Invariant:** Every HTTP stub fixture uses a **blocking**
  listener, blocking accept, and blocking reads. A connection that
  dies before a complete request is read, or whose response cannot
  be written, is **counted** (`Stub::dropped`) and tests assert the
  count is zero — never silently swallowed.
- **Why / what failed:** A7b's Windows failure: a fixture with a
  non-blocking listener looked fine on Linux and flaked on Windows,
  because on Windows an accepted socket *inherits* the listener's
  non-blocking mode — the first read returned `WouldBlock`, the
  fixture's loop swallowed the error and dropped the connection,
  surfacing as socket error 10053 in one test and a mysteriously
  empty answer in another. The full record is
  `docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md`. The established
  fixtures (`ai/tests/ai_client.rs`, `ai_session.rs`, `ai_stored.rs`)
  are the pattern to copy.
- **Enforced by:** the fixture code itself — `Stub::dropped` in
  `ai/tests/ai_host_proof.rs`, `cli/tests/cli_ask.rs`,
  `cli/tests/cli_command.rs`, with `assert_eq!(stub.dropped(), 0)`
  at the call sites. There is no lint for this; a new fixture that
  sets a listener non-blocking reintroduces the incident.

### Windows target checks use `--tests` / `--all-targets`

- **Invariant:** Checking the Windows target (or any target) for
  compile errors must include test code: `cargo check --tests` /
  `--all-targets` (CI runs `cargo test --all` per package).
- **Why / what failed:** A lib-only check passed while Windows-only
  errors sat in test code — the blind spot cost a full verification
  round-trip. Test code is code; on a cross-platform project it is
  where platform APIs concentrate.

### Test results account for every required target

- **Invariant:** Test results are reported per package and per target, never as one bare aggregate. Every required target is explicitly accounted for as passed, failed, or not run. A target skipped because an earlier suite failed is **NOT RUN**, not implicitly passed. Windows totals may differ from Linux totals because of platform-gated tests.
- **Verification:** Use `--no-fail-fast` for broad Cargo regression runs. Explicitly invoke affected test targets during targeted verification. An environmental failure must be resolved and the affected verification completed before claiming a pass.
- **Why / what failed:** During SE2-H3b-M, unrelated ENOSPC failures in the CLI binary tests prevented Cargo from reaching `cli_pipes`. The reported 166 passing tests concealed an unexecuted integration suite containing six real subprocess regressions. Native macOS verification exposed them; all six were subsequently reproduced locally.


### Parallel is the default; serial is a diagnostic

- **Invariant:** Tests run with the default parallel harness.
  `--test-threads=1` is a diagnostic tool for isolating a failure,
  never the configuration a fix is validated under, and never a fix
  for a flake.
- **Why:** The A7b flake was timing-sensitive precisely under
  parallel load; serialising would have hidden it, not fixed it.
  The fixture was fixed; the parallelism stayed.

### Success claims must be mechanism-verified — the clipboard rule

- **Invariant:** "Copied to clipboard" is printed on Windows only
  when the Win32 clipboard API actually succeeded
  (`OpenClipboard` / `SetClipboardData(CF_UNICODETEXT)`, bounded
  retry on open). On Linux/macOS the mechanism is OSC 52, which is
  fire-and-forget: there, "copied" means the sequence was
  *emitted*, not that any terminal honoured it — do not upgrade
  that wording.
- **Why / what failed:** The OSC 52 build printed "copied" in
  Git Bash while mintty silently dropped the sequence behind its
  own setting; the clipboard never changed. A success claim the
  mechanism cannot back is a false report, however good the code
  path looks.
- **Enforced by:** `windows_set_clipboard_text` and
  `platform_clipboard_copy` in `cli/src/main.rs` (the seam returns a
  result; the note prints only on success, failure gets its own
  note, exit stays 0). Test:
  `command_clipboard_copy_never_claims_a_failed_copy`
  (`cli/src/main.rs`). The editor's OSC 52 helper
  (`tui/src/clipboard.rs`) documents the same limit: callers may
  report text was handed to the terminal, never that a read-back
  succeeded.

### Before any manual verification pass: pull and rebuild

- **Invariant:** The ritual before a hands-on verification pass is
  `git pull` followed by a rebuild, so `target/release` is current.
- **Why / what failed:** Two of the owner's bug reports were
  pre-pull binaries — real investigation time spent on code that
  was no longer the tip. A bug report against a stale binary is
  indistinguishable from a real one until someone checks.

### Native WSL builds run from the ext4 checkout, not under `/mnt/c`

- **Invariant:** Linux verification in WSL runs from the persistent
  Linux-native checkout `/home/blacketherjojo/src/gev` (Windows path
  `\\wsl.localhost\Debian\home\blacketherjojo\src\gev`) with its
  native Cargo target `/home/blacketherjojo/src/gev/target`. Do not
  run Cargo verification from `/mnt/c/Users/ncode/scripts/gev` (9p)
  and do not point Linux builds at the Windows target. The repository
  `.cargo/config.toml` resolves `target-dir = "target"` relative to
  the checkout, so the native checkout automatically uses ext4; the
  Windows checkout keeps its own `/mnt/c` target.
- **Commands (from `~/src/gev`):**
  - SE2a.1 targeted verification:
    `cargo test --manifest-path ai/Cargo.toml --lib --test se2a1_unix --test se2a1_unix_probes --test se2a1_unix_reclamation`
  - Full gev-ai verification:
    `cargo test --manifest-path ai/Cargo.toml --all-targets`
  - Sync committed Windows revisions into native:
    `wsl.exe bash -lc 'cd ~/src/gev && git fetch windows && git switch <branch> && git merge --ff-only windows/<branch>'`
  - Sync committed native revisions into Windows: from
    `C:\Users\ncode\scripts\gev`, `git fetch native <branch>`.
  - WSL git is `/home/blacketherjojo/.local/bin/git` (local Debian
    git wrapper; the distro has no system git).
- **Why / measured:** Compiling the SE2a.1 benchmark from `/mnt/c`
  (9p) took 233.16 s versus 105.49 s cold on the native ext4 target;
  test execution took 13.70 s versus 8.40 s. The native checkout and
  target persist across agent sessions; sync only committed revisions
  through git and never copy or share `target/`.

### CI verification lanes: targeted Unix development vs milestone acceptance

- **Invariant:** Intermediate Unix corrections are verified through
  the scoped workflow-dispatch lane
  `gh workflow run test.yml --ref <branch> -f scope=unix-dev`, which
  runs the SE2a.1 Unix probes, supervision tests and targeted
  `gev-ai` unit tests on Ubuntu, Apple Silicon macOS and Intel macOS
  with an isolated Cargo cache, without release, installer or
  lifecycle jobs. A milestone is accepted only with `scope=full` at
  the exact implementation revision
  (`gh workflow run test.yml --ref <revision> -f scope=full`), which
  runs the complete 12-job matrix. `main` pushes and pull requests
  keep automatic full-matrix verification; do not weaken or bypass
  them. A `scope=unix-dev` pass is corrective evidence, not milestone
  acceptance.
- **Why:** Fast targeted Unix loops avoid waiting on unrelated
  release, installer and lifecycle jobs during correction, while the
  exact-revision full matrix remains the mandatory cross-platform
  gate for accepted milestones.

### WSL interop is a documented limitation, not a detection bug

- **Invariant:** A Windows `gev.exe` launched from WSL bash has the
  WSL interop host as its parent process, so parent-process shell
  detection cannot see the Linux shell. This is documented
  behaviour. The workarounds are `--shell bash` or running the
  Linux build inside WSL. Do not "fix" detection for this case.
- **Why:** The parent chain genuinely does not contain the Linux
  shell; any heuristic that guessed it would misdetect the native
  cases the precedence order (below) was built for.

### Leaked model control tokens are a provider quirk — do not strip answers

- **Invariant:** A stray control token in an answer (e.g. a leaked
  `<vit>` in one DeepSeek-via-Moyu answer) is parked as a provider
  quirk, by the owner's decision. There is **no** blanket tag
  stripping of answers, and none may be added as a "cleanup".
  Think-tag stripping exists **only** inside the two extraction
  cleaners (`gev -c`'s `clean_command_output`, A8i's
  `extract_proposal`), where the stripped text is machine-consumed,
  by design.
- **Why:** Blanket stripping would eat legitimate HTML/XML answers.
  The cure is worse than the quirk.

### macOS shell detection is env-only, deliberately

- **Invariant:** Parent-process shell detection is implemented on
  Windows (one ToolHelp snapshot) and Linux (std-only `/proc`) and
  **deliberately not** on macOS, where detection falls back to the
  environment layer. No unverified native code gets added to fill
  the gap.
- **Why:** A wrong native implementation is worse than an honest
  fallback; the env layer's answer on macOS is correct in the
  common case and the basis is always reported (see the `-c` shell
  precedence under Product invariants).
- **Enforced by:** `parent_exe_name` in `cli/src/main.rs` — the
  `#[cfg(not(any(windows, target_os = "linux")))]` arm returns
  `None` by construction, and its doc comment records the ruling.

---

## Product invariants

### gev has no reset option — a clean slate is a manual, two-part operation

- **Invariant:** There is deliberately no `gev reset`. A true clean
  slate is: rename the config directory aside **and** delete the
  `gevcard` entries in the OS credential manager. Renaming the
  directory alone is *not* a clean slate.
- **Why / what failed:** Keys held by the keyring backend live in
  the OS store (Windows Credential Manager, service `gevcard`,
  username = credential id), not in the config folder. After a
  folder-only "reset", a re-added provider whose generated id
  collides (e.g. `openrouter-main`) silently resolves the **old**
  key, and the automatic key prompt never appears — corrupting
  exactly the clean-config test the user was trying to run.
- **Enforced by:** absence — no reset verb exists in either host —
  and documentation: `docs/archive/checkpoints/A6G-MANUAL-VERIFICATION.md` §0 spells out both
  halves. Do not add a reset that only does the folder half.

### The editor's save path is hash-guarded; undo crosses saves through the same guard

- **Invariant:** Saving an edit session re-reads the file and
  compares its hash against the hash captured at open / last save.
  A mismatch refuses the save and offers reload — nothing is ever
  force-written. Undo is snapshot-based (typing coalesced, depth
  100) and its history **crosses the save boundary**: undoing past
  a save persists the restoration through the same hash-guarded
  `save_edit`, so an external change since the save makes the undo
  refuse like any other save. A never-saved session never writes on
  undo.
- **Why:** The hash guard is the only thing standing between an
  edit session and silently overwriting another program's (or the
  user's other editor's) changes. An undo that bypassed it would
  reintroduce exactly that overwrite, wearing a friendly face.
- **Enforced by:** `Model::save_edit` (hash guard) and
  `Model::undo_edit` / `redo_edit` in
  `tui/src/app/edit_session.rs`; the engine in `tui/src/edit.rs`
  (`UNDO_DEPTH`, `EditState::undo` / `redo` reporting the crossing,
  `absorb_history` carrying the stacks over a save).

### Wrapper chains: edit resolution uses the chain head, never the chain target

- **Invariant:** A display node compresses a wrapper-link chain
  into one row numbered by the **chain head's** start line. Edit
  entry (Enter) resolves the section at the head path — the buffer
  is the head section's range — and the chain target is a display
  concept only (header description / comment). Enter on a chain-head
  row lands on the displayed line.
- **Why / what failed:** Edit entry originally resolved
  `node.target` — the chain's end. On a Markdown list whose items
  chain (README line 46 was the live case), Enter landed on the
  target's line instead of the displayed one, and the head's own
  lines fell outside the buffer entirely. Full record:
  `docs/archive/checkpoints/MD-ENTER-FIX-RECOVERY.md`.
- **Enforced by:** `Model::enter_edit` in
  `tui/src/app/edit_session.rs` (resolves `section_at(…, &path)`
  where `path` is already the head path; the save path re-enters
  the same head section). Tests (`tui/src/app/tests.rs`):
  `enter_on_markdown_chain_head_row_lands_on_the_displayed_line`,
  `enter_on_python_wrapper_chain_row_lands_on_the_displayed_line`.

### `gev -c` shell precedence: explicit > parent > env > platform fallback

- **Invariant:** The dialect a generated command targets is chosen
  in exactly this order: an explicit `--shell`, then a recognised
  **immediate** parent process (one process, one level — never an
  ancestry walk), then environment detection, then the platform
  fallback. Windows PowerShell 5.1 and PowerShell 7 (`pwsh`) are
  **distinct dialects**. The basis (explicit / parent / detected /
  fallback) is printed on the progress line — a fallback never
  masquerades as a detection.
- **Why:** Environment inheritance misdescribes the launching shell
  in both nesting directions (pwsh→bash inherits the pwsh
  footprint; bash→pwsh inherits `$SHELL`). The parent process is
  the process that actually launched gev. And 5.1 vs 7 differ in
  syntax a generated command may use.
- **Enforced by:** `resolve_command_shell`, `parent_shell`,
  `shell_dialect_for_parent_name`, `detect_shell` in
  `cli/src/shell.rs`. Tests (`cli/src/tests.rs`):
  `shell_names_distinguish_the_powershell_dialects`,
  `the_parent_shell_beats_contradictory_env_evidence`,
  `parent_exe_names_map_to_dialects`,
  `the_parent_basis_prompt_carries_no_fallback_hedge`.

### CLI output contract: stdout is the answer, everything else is stderr

- **Invariant:** For a CLI ask, stdout carries **only** the final
  answer. Progress, refusals, notes and clipboard sequences go to
  stderr. Logging follows the recording policy above; ordinary one-shot
  invocations share no conversation history;
  invocation-local `--provider` / `--model` overrides apply once
  and never persist, and never fall back to the configured
  selection when their target is gone or blocked.
- **Why:** gev is built to be piped and scripted. One stray note on
  stdout corrupts every downstream consumer, and a persisted
  "one-off" override silently rewrites the user's configuration.
- **Enforced by:** the output discipline throughout `cli/src/main.rs`
  (the module doc states the contract); test
  `command_overrides_apply_once_and_never_persist`
  (`cli/tests/cli_command.rs`).
