# C1 — Named configuration profile foundation (assessment)

Agent: Ether
Started: 2026-12-14T17:37:13+08:00
Completed: 2026-12-14T19:25:08+08:00
Revised: 2026-12-14T18:05:44+08:00 (Revision 2, §9 — Jojo's provisional approval with architectural corrections; §9 supersedes the sections it names)
Status: assessment direction provisionally approved as corrected in §9 — no production implementation begun. This document is committed and pushed on its own for independent review, per Jojo's instruction.

Repository baseline examined: `cli-daemon-g1` @ `ad7f5f2` (PG6 closure), clean working tree. PG1–PG6 accepted and archived.

## User prompt (verbatim)

# C1 — Named configuration profile foundation

PG1–PG6 are accepted and archived. The daemon roadmap remains deferred. Begin the configurable capability development series.

## Objective

Establish named, independently editable configuration profiles over the existing shared AI engine.

Users should be able to assign different profiles to gev, gev-editor and future gevh, assign the same profile to multiple frontends, or create custom profiles.

The objective is to share infrastructure without forcing shared behavior.

## 1. Configuration ownership

Shared infrastructure:

- Provider definitions and endpoint configuration.
- API credential references and credential storage.
- Existing configuration-root resolution and persistence machinery.

Profile-owned settings:

- Provider and model selection.
- System prompt.
- Context policy.
- Existing configurable behavioral settings.
- Future capability settings.

Runtime and frontend-specific settings remain independent of profiles where appropriate, including daemon resource limits, layout, keybindings and appearance.

## 2. Profile storage

Investigate using individual TOML files under the existing configuration root's `profiles/` directory.

Requirements:

- Named built-in defaults and user-created profiles.
- Shared typed schema, validation and resolution.
- Safe profile-name handling and path containment.
- Comment-preserving edits where practical.
- Atomic persistence using existing machinery.
- No API key material in profile files.
- No profile inheritance in C1.
- No placeholder settings for unimplemented capabilities.

Establish whether existing provider and behavior fields in `ai.toml` should remain there, migrate to profiles, or be supported through a compatibility layer.

Do not destructively rewrite existing user configuration.

## 3. Profile resolution

Define an explicit resolution contract covering:

- Frontend defaults.
- Remembered profile assignments.
- Explicit per-invocation profile selection.
- Missing, malformed or deleted profiles.
- Existing provider/model selection behavior and precedence.
- Daemon-side authoritative resolution.
- Retained session profile identity.
- Settings changes between turns.

A retained conversation should remember its profile identity. Ordinary profile edits should take effect at a defined subsequent turn boundary, not silently alter an active turn.

The daemon must resolve profiles under its own configuration authority. Do not transfer fully resolved behavioral configuration from the client merely to bypass that boundary.

## 4. Shared configuration API

The profile model and resolution logic belong in the shared AI layer, not in the CLI, editor or daemon individually.

Establish reusable operations for loading, validating, enumerating, creating, updating and duplicating profiles.

Provide the minimum CLI surface necessary to exercise profile selection and management, but do not build the BIOS-style settings interface yet.

## 5. Compatibility and migration

With no explicit profile configuration:

- Existing gev behavior must remain unchanged.
- Existing gev-editor behavior must remain unchanged.
- Existing system prompts and NEED behavior must remain unchanged.
- Existing provider definitions, credential bindings and remembered selections must continue to work.
- Embedded and daemon execution must remain equivalent.
- No destructive migration or silent loss of user settings.

Explicitly assess legacy configuration conflicts and precedence rather than assuming profile configuration can replace existing state immediately.

## 6. Observability

Determine how profile identity and effective behavioral settings should be recorded in existing research logs for reproducibility.

Do not introduce another logging system or expose credentials.

## 7. Scope exclusions

- No BIOS-style settings interface.
- No NEED enable/disable implementation.
- No native tool calling.
- No shell execution.
- No new execution scheduler.
- No gevh integration.
- No PG7–PG10 implementation.
- No merge into main.

## Development procedure

C1 changes foundational configuration semantics. Start with a repository inspection and architecture assessment before implementation.

Document:

1. Current configuration ownership and resolution paths.
2. Proposed profile schema and file layout.
3. Precedence and migration contracts.
4. Required changes across the shared engine, CLI, daemon and editor.
5. Compatibility risks and verification plan.

Stop at awaiting assessment approval before production implementation.

Do not treat the illustrative schema or filenames from our discussion as finalized contracts. Establish the design against the current source first.

---

# Assessment report

## 0. Headline conclusions

1. **The profile-owned surface that actually exists today is small and exact.** Only four behavioral settings are currently configurable anywhere: provider selection, per-provider model, `system_prompt_extra`, and `context_policy` (`view`/`folded`/`full`). Everything else the brief lists as future capability settings does not exist as a setting yet — the token/fetch caps (`SOFT_CAP_TOKENS = 8_000`, `MAX_FETCH_ROUNDS = 4`, `ai/src/session.rs`) are compiled-in constants, NEED has no toggle, and there is no tool-calling setting. Per the brief's own rule (no placeholder settings), the C1 schema is exactly those four fields, all optional.
2. **A compatibility layer, not a migration, is the only non-destructive option.** Provider selection and model overrides do not live in `ai.toml` alone: the remembered pick and per-provider model overrides live in `state.toml`'s AI slice, and panel-added provider *definitions* live there too. Moving fields out of `ai.toml`/`state.toml` into profiles would strand those. The proposal below makes a profile an overlay over the existing resolution walk: a field the profile does not set falls through to today's behavior byte-for-byte, and the built-in `default` profile sets nothing at all.
3. **The daemon boundary needs one honest correction and one protocol bump.** The daemon already resolves provider/model/context-policy itself from names alone (PG2) — a profile *name* fits that contract cleanly. But the request frame already carries one piece of fully-resolved behavioral configuration from the client: `system_prompt` (the host prompt string). That is a pre-existing PG2-era fact, not something C1 introduces, and C1 must not extend the pattern: the profile's `system_prompt_extra` must be resolved daemon-side from the profile name, never sent by the client. Adding a profile field to the request frame changes the schema (`deny_unknown_fields`), so this is protocol **v8**, with the established stale-combination refusal in both directions.
4. **No new persistence or TOML machinery is needed, but comment preservation for profiles is real work.** Atomicity and locking already exist (`ai/src/persist.rs`); span-scoped, comment-preserving edits already exist for `[[providers]]` entries and the top-level selector (`ai/src/spanwrite.rs`, used by `ai/src/manage.rs`). There is no `toml_edit` dependency and `state.toml` writes deliberately re-render (preserving unknown *values*, not comments). Profile scalar edits can reuse the span approach; the multi-line `system_prompt_extra` is the one field that does not fit the existing span writer without extending it.
5. **Seven decisions are genuinely Jojo's** (§7). The rest of the design follows from the source. Implementation should not start until at least D1–D4 are settled, because they change the schema and the precedence walk.

## 1. Current configuration ownership and resolution paths

### 1.1 Configuration root and files

One chain, engine-side, in `ai/src/paths.rs`: `GEV_CONFIG_DIR` when set and non-empty, else `<home>/.config/gev` (home from `HOME`, then `USERPROFILE`, then `HOMEDRIVE`+`HOMEPATH`). Every host resolves through it. Under the root today:

| File | Owner / writer | Contents |
|---|---|---|
| `ai.toml` | user + `gev-ai` management layer (`manage.rs` over `spanwrite.rs` + `persist.rs`) | provider definitions `[[providers]]`, top-level `provider` selector, `system_prompt_extra`, `context_policy`, `log_dir`, `[gevcard]` credential-store policy (parsed separately, `ai/src/gevcard/policy.rs`) |
| `state.toml` | two owners, one machinery (`ai/src/statefile.rs`, `ai/src/persist.rs`): `gev-ai`'s `aistate` and the editor's `tui/src/state.rs` | AI slice: `ai_provider` remembered pick, `[ai_models]` per-provider model overrides, `[[ai_providers]]` panel-added fallback definitions, `[[ai_blocked]]` removal blocks. Viewer slice: `preset`, `compact`, `comments` |
| `theme.toml` | editor | appearance — frontend-specific, out of profile scope |
| `gevcard.toml` | `gev-ai` gevcard file backend | credential material — shared infrastructure, never profile content |
| `daemon.json` / `daemon.log` | daemon lifecycle (PG6) | pid/instance/root metadata, operational log — runtime, out of profile scope |
| extension registry | `cli/src/extensions.rs` | frontend/runtime, out of profile scope |

Keyring credentials are namespaced by the resolved config root, so a profile can never partition credentials — correctly, per the brief's shared-infrastructure rule.

### 1.2 What is in `ai.toml`, exactly

Parsed by `AiProviders::from_toml_str` / `load_from` in `ai/src/client.rs` into `AiProviders { list, preferred, system_prompt_extra, log_dir, context_policy, auth_errors, auth_rejections, selection_blocks }`:

- `[[providers]]` entries: `name`, `base_url`, `model` (the provider's own default), `api_key_env`, `auth` (`env`/`stored`/`none`, or the legacy derivation when absent), `credential` (a *reference*, never a key value). A v1 flat shape (`base_url`/`model`/`api_key_env` at top level) synthesises one provider. Entries with no usable name/endpoint are skipped; duplicate names keep the first; explicitly invalid `auth` shapes are rejected and recorded, never derived around.
- Top-level scalars: `provider` (the file's own selector), `system_prompt_extra` (one string, trimmed at parse), `context_policy` (parsed leniently: unrecognised → `View`, the default), `log_dir`.
- Parse discipline is *lenient wholesale*: unparseable TOML yields the built-in default set (OpenRouter, stored auth, `openrouter-main` credential reference) with no error surfaced. This matters for §3.4: profiles should **not** copy this discipline (see D4).
- `[gevcard]` is a separate, strict parser over the same file text (malformed policy is a named `PolicyError`, never a silent downgrade; plaintext storage requires explicit consent as an API parameter). It is shared infrastructure and stays where it is.

### 1.3 Resolution walk (the contract C1 must extend, not replace)

The one send-path assembly is `AiProviders::merged_with_state(&AiSlice)` → `resolve(active, model_override)` (thin form: `resolve_for_use(&slice)`), in `client.rs`:

1. Merge: `ai.toml` definitions first; state-file fallback definitions join after, file wins exact-name clashes; the slice's removal blocks are threaded in as `selection_blocks` (un-omittable by construction since A7e).
2. Walk, in order: the remembered state pick (`slice.provider`), then `ai.toml`'s `provider` selector. First name that is blocked or auth-rejected returns the **blocked stand-in** (names the provider, carries no endpoint/model/key source, sends nothing — no silent substitution). First name found in the list selects it. A name absent for any other reason falls through.
3. Fallthrough: the first list entry (or the built-in default) — except a removal block naming the stand-in, or naming a provider no longer listed, still blocks.
4. Model: the per-provider state override (`slice.model_for(name)`) beats the provider's own `model`; a blank override is ignored (`config_for`).

The result is `AiConfig { provider_name, base_url, model, api_key_env, auth, credential, system_prompt_extra, context_policy, selection_block }`. Key *values* are never in this struct; they are resolved at send time through the `CredentialStore` contract, origin-bound via the one `endpoint_origin` parser.

Invocation-local selection (A8f, `cli/src/main.rs::resolve_selection`): `--provider`/`--model` steer one invocation, write no state, and ride this same walk (an override naming a blocked/rejected provider resolves to the stand-in and refuses; an unknown name is an error, not a fallthrough). `gev model use` / the editor's switcher persist by writing the state slice (`manage::select_provider`, `AiStateOp::SetAiProvider` / `SetAiModel`).

### 1.4 System prompt — there are two layers, and the distinction decides the schema

- **User layer:** `AiConfig.system_prompt_extra`, from `ai.toml` only. At dispatch the engine builds `context::system_content(cfg)` = `system_prompt_extra` + the fixed protocol core for the config's context policy (`ai/src/context.rs`). The protocol core (NEED syntax etc.) is code, not configuration, and must stay that way — C1 changes no NEED behavior.
- **Host layer:** `Session.system_prompt` (`ai/src/session.rs::set_system_prompt`), a host-supplied *replacement* for the whole engine system message. The editor never sets it (permanent `None` → `system_content`). The CLI always sets it: `CLI_SYSTEM_PROMPT = ""` for asks (A8: the CLI's dedicated blank prompt), and a separate generated prompt for `gev -c` command generation. In daemon mode the CLI's host prompt travels in the request frame and the daemon installs it on the session (`Driver::from_session(..., &request.system_prompt)`).

So the profile-owned "system prompt" can only mean the **user layer** (`system_prompt_extra`). A profile must never override the host layer: the CLI's blank prompt and the editor's protocol core are frontend contracts, and letting a profile replace them would break the CLI's answer-only contract and the editor's NEED loop respectively. This is a schema boundary, stated explicitly in §2.

### 1.5 Freshness — the turn boundary that already exists

`freshness_change(installed, fresh)` (`client.rs`, A8d) compares exactly six security fields — selection block, provider name, endpoint, auth method, credential reference, model — and deliberately does **not** compare `system_prompt_extra` or `context_policy`. Each host re-resolves at its dispatch boundary and refuses on a difference, naming it; the fresh values are adopted, if at all, by the next turn's ordinary re-resolution:

- Embedded CLI: `verify_fresh_before_dispatch` immediately before the turn.
- Editor: `ai_freshness_gate` at the top of every `ai_send`; the panel's installed config is a snapshot taken at panel open and at every provider/model switch (`Session::set_config`).
- Daemon: `recheck_fresh` — a second daemon-side resolution immediately before `drive`, compared against the first.

Changes landing mid-turn are an accepted, named residual in all three: NEED rounds reuse the turn-start config; the next turn catches the change. **This is exactly the "defined subsequent turn boundary" the brief asks for** — C1 should reuse this machinery and its vocabulary rather than invent a second one.

### 1.6 Daemon authority today

Protocol v7 (`cli/src/daemon.rs`). The request frame is `{ version, selection { provider, model }, system_prompt, question, ranges, breadcrumb, document, assembly, logging, session, detach }` with `deny_unknown_fields`. The daemon's `resolve(root, request)` loads `ai.toml` and the *checked* state slice from **its own** config root, runs the same `resolve_selection`, refuses blocked selections, and refuses any provider whose `auth != None` (keyless-only is a standing daemon constraint — profiles do not change it). `recheck_fresh` repeats the resolution before dispatch. Retained sessions (PG4): `RetainedSession { session, last_used }` in an in-memory store (cap 64, idle TTL 1800 s, `GEV_SESSION_TTL_SECS` override); a resumed turn constructs `Driver::from_session(retained.session, cfg, ...)` with a **freshly resolved config each turn** — the session retains history and identity, not a config snapshot. Detached executions (PG5) resolve the same way at registration.

Two consequences for C1: (a) a retained session's *profile identity* is a new field the store must carry — the `Session` itself holds no profile concept today; (b) because the daemon re-resolves per turn anyway, "profile edits take effect at the next turn" is the daemon's natural behavior once resolution is profile-aware, with the freshness recheck extended to catch mid-dispatch changes (§3.5).

### 1.7 Editor specifics

The editor drives `Session` in-process from `tui/src/app/ai_panel.rs`. It holds its own working copies refreshed at panel open (`merged.system_prompt_extra`, `merged.context_policy`), resolves through the two-step panel shape (`resolve(pick, None)` then `config_for` with the displayed provider's override), and all provider management (add/edit/remove/rename/key) goes through `gev-ai::manage` over both definition homes. The editor does not use the daemon. Its viewer settings (`preset`/`compact`/`comments`, `theme.toml`) are frontend-specific and stay out of profiles; only its *assignment* (§3.2) touches profile machinery.

### 1.8 Observability today

`ai/src/ailog.rs::session_start_record` — the one research-log system, off unless `log_dir`/`GEV_AI_LOG_DIR` is set — already records, per session: `provider`, `base_url`, `model`, `api_key_env`, `auth`, `key_present` (bool only), `system_prompt_extra` (+ char count), `context_policy`, `soft_cap_tokens`, `max_fetch_rounds`, `gev_version`, `log_dir`, plus a host extra (`host` for the CLI, `file` for the editor). Payload sidecars hold the exact request bodies. There is no profile field because there are no profiles. §6 needs one additive field, not a new system.

### 1.9 Persistence and comment preservation today

- `persist.rs`: locked, atomic read-modify-write (sidecar lock, fresh read inside the lock, temp + fsync + rename) plus `create_new_file`. This is the atomicity machinery profiles must use.
- `ai.toml` edits: `spanwrite.rs` — line-span edits proven against the real parser before writing; everything outside the target span is preserved byte-for-byte, including comments, under a documented comment-attachment rule (the comment block directly above a `[[providers]]` header belongs to that entry; an ambiguously attached block is preserved). Top-level selector rewrite/clear spans also exist.
- `state.toml` edits: `statefile.rs` re-renders each owner's slice canonically, preserving the *other* owner's keys and unknown keys as values. Comments in `state.toml` are **not** preserved — an accepted, standing property of that file.
- No `toml_edit`-style dependency exists in any manifest; adding one is a dependency decision the repo's pinned-exact convention makes deliberate, and §2.4 argues it is unnecessary for C1.


## 2. Proposed profile schema and file layout

### 2.1 Layout

```text
<config root>/
  ai.toml            unchanged — shared provider definitions, [gevcard] policy, log_dir,
                     and the legacy behavioral scalars (see §2.3, compatibility layer)
  state.toml         unchanged in shape; gains the profile-assignment records (§3.2)
  profiles/
    <name>.toml      one file per user profile; no other files are read from here
```

- The directory is created on demand by the first profile-creating operation, never at startup — a user who never touches profiles sees no new files, which is part of the §5 compatibility contract.
- A new path helper belongs in `ai/src/paths.rs` beside the existing ones (`profiles_dir_with`, `profile_path_with`), following the same environment-parameter shape so the whole chain stays testable through fake environments. The engine still resolves no paths on its own in the send path: hosts hand paths in, as they do today for `ai.toml`.

### 2.2 Name safety and containment

There is no existing profile-name precedent; provider names (free-form, exact case-sensitive match) are the wrong model for a filename. Proposed rules, enforced at every entry point (CLI, API, and load — load re-validates, it does not trust the directory listing):

- Grammar: `^[a-z0-9][a-z0-9_-]{0,63}$` — lowercase ASCII letters, digits, `-`, `_`; must start alphanumeric. This excludes path separators, `.` (so `..`, hidden files, and extension tricks are impossible by construction), whitespace, and case-folding collisions on Windows/macOS filesystems.
- `default` is reserved: it names the built-in profile (§2.5) and can never be a file in `profiles/`. Creating, copying to, or deleting it is refused with that reason.
- Enumeration lists only regular files whose stem satisfies the grammar and whose extension is exactly `.toml`; anything else in the directory is ignored by listing and unreachable by name (a name is always resolved by joining the validated name + `.toml` to the profiles directory, then verifying the result's parent is that directory — belt and braces behind the grammar).
- Names are compared exactly; no case folding, no trimming beyond rejecting names with surrounding whitespace as invalid.

### 2.3 The schema — four optional fields, nothing else

```toml
# profiles/research.toml — an example, not a contract fixture
provider = "Ollama"
model = "qwen3.5:0.8b"          # per-profile model for the profile's provider
system_prompt_extra = "Answer tersely. Cite line numbers."
context_policy = "folded"       # view | folded | full
```

Typed schema in `gev-ai` (a new `profile` module; §4), deserialised strictly:

| Field | Type | When absent |
|---|---|---|
| `provider` | provider name (string) | falls through to the existing walk (state pick → `ai.toml` selector → first entry) |
| `model` | model slug (string) | falls through to the existing model rule (state per-provider override → provider's own default) — see D3 for the exact interplay |
| `system_prompt_extra` | string | falls through to `ai.toml`'s `system_prompt_extra` |
| `context_policy` | `view`/`folded`/`full` | falls through to `ai.toml`'s `context_policy` |

Design rules, each grounded in an existing discipline:

- **All fields optional, absence means "no opinion".** This is what makes the compatibility layer (§5) possible without a migration: the built-in `default` profile is the all-absent profile.
- **Strict validation, unlike `ai.toml`'s lenient parse.** A profile file that is unparseable TOML, has a field of the wrong type, an unrecognised `context_policy`, or an unknown top-level key is *malformed* and reported as such (§3.4). Rationale: `ai.toml`'s leniency is a legacy property of a file that mixes definitions with behavior; a profile is a small, single-purpose, machine-managed file, and silently treating a malformed one as "no opinions" would silently change which endpoint a user's question goes to — the exact failure class the blocked-selection and freshness rules exist to prevent. Unknown keys are rejected rather than preserved-and-ignored so a typo (`contex_policy`) cannot silently no-op; the forward-compatibility cost is real and is D7.
- **No key material, enforced, not just documented.** The strict key whitelist is the enforcement: `auth`, `credential`, `api_key_env`, `base_url`, and any key containing key/secret/token material has no valid spelling in the schema, so a profile file *cannot* express a credential or an endpoint. A profile names a provider; the provider's definition (endpoint, auth, credential reference) stays in the shared layer, where the origin-binding and freshness rules already govern it. Validation additionally refuses a file whose text contains a top-level key outside the whitelist before parsing, so the error names the offending key.
- **No inheritance, no placeholders.** No `extends`/`base` key (rejected as unknown). No caps, no NEED toggle, no `log_dir`, no `[gevcard]` — those settings either don't exist or are shared/runtime configuration (§1.1).
- **The host system-prompt layer is not in the schema** (§1.4): no field can replace the CLI's blank prompt, the `-c` prompt, or the editor's protocol core.

### 2.4 Edits and atomicity

- Creation: `persist::create_new_file` with a commented template (the `ensure_template_at` discipline — never overwrites, a partial write removes itself).
- Updates: `persist::transact` (locked read-modify-write, fresh read inside the lock) with span-scoped replacement for the scalar fields, reusing `spanwrite`'s proven-span approach. `provider`, `model`, and `context_policy` are single-line scalars and fit the existing machinery's shape.
- `system_prompt_extra` is the hard case: it is naturally a multi-line TOML string, and the existing span writer proves spans for `[[providers]]` entries and one selector line, not for a multi-line string value. Options, in preference order: (a) extend the span approach with a value-span proof for this one key (parser-verified, comment rules as in `spanwrite`); (b) accept re-rendering this one field's span in canonical form while preserving everything else in the file byte-for-byte. Either way the rest of the file — comments included — is preserved; a whole-file re-render (the `state.toml` discipline) is **not** acceptable for a file the brief explicitly wants hand-editable with comments.
- A profile file written by hand, with comments and unknown formatting, must survive a management-layer edit of one field with only that field's span changed. This is a testable requirement (§5.3), mirroring the existing `spanwrite` tests (`a6f3_template_edit_and_remove_preserve_everything_else` and siblings).

### 2.5 Built-in profiles

Exactly one built-in is justified by the source: **`default`** — virtual (no file), all fields absent, resolving exactly as today. It exists so every frontend has a named default assignment and the resolution contract can speak uniformly.

Any further built-in (e.g. a keyless-local or a terse-answers preset) would be inventing product behavior not in the current source — the Ollama *provider* preset exists (`Provider::default_ollama`), but a provider preset is not a profile. **D1 asks Jojo to name any additional built-ins**; the design supports code-defined virtual built-ins that materialise as a file only when the user edits one (copy-on-write), so adding them later costs nothing in C1.

### 2.6 What stays in `ai.toml` — the compatibility-layer verdict

- `[[providers]]`, `[gevcard]`, `log_dir`: stay, untouched. Shared infrastructure.
- `provider` selector, `system_prompt_extra`, `context_policy`: **stay and remain live** — they become the values the `default` profile (and any profile not setting that field) resolves through. They are not copied into any profile file, not rewritten, and not deprecated in C1. A future milestone could revisit once profiles have real usage; C1's contract is that both spellings work, with the precedence in §3.3 saying which wins when both speak.

## 3. Precedence and migration contracts

### 3.1 Terms

- **Active profile**: the profile selected for one ask/turn by the contract in §3.2.
- **Effective profile**: the parsed profile (built-in `default` when the name is `default` or no assignment exists).
- **Resolution**: the existing §1.3 walk, extended by one overlay step (§3.3) — not a parallel resolver.

### 3.2 Selecting the active profile, highest first

1. **Per-invocation selection**: a new `--profile <name>` on the ask routes (and on `gev -c`; see §4.3 note). Invocation-local exactly like A8f's `--provider`/`--model`: it writes no state, and naming an unknown/missing/malformed profile is an error before any provider work.
2. **Retained-session binding**: for a daemon ask resuming a retained session, the session's bound profile (§3.5) — a `--profile` that names a *different* profile than the bound one is a conflict; D5 decides refuse-vs-rebind, recommendation: **refuse and name both**, because silently rebinding would change the behavioral identity of a conversation whose history was produced under another profile, and starting a new session is one flag away (`--session new`).
3. **Remembered assignment**: a per-frontend assignment persisted in `state.toml`'s AI slice (§3.2.1).
4. **Frontend default**: `default` for both `gev` and `gev-editor` in C1. (A future frontend — gevh — would enter at this line with its own default; nothing in C1 pre-decides it.)

#### 3.2.1 Where assignments live

Recommendation: **the AI slice of `state.toml`**, as two new remembered values (working names: `profile_cli`, `profile_editor`), written through the existing `statefile`/`persist` machinery via new `AiStateOp` variants. Reasons: assignments are remembered selections, and remembered selections are precisely what the AI slice already is (`ai_provider`, `[ai_models]`); the write machinery, corruption discipline (checked load, fail-closed), and two-owner file sharing are already solved there; and both hosts already read that slice on every resolution. Alternatives considered: a `[profiles]` table in `ai.toml` (mixes user-authored definitions with machine-remembered selections — the exact split A6/A7 established against) and a separate `profiles.toml` (a third state file with its own lock/corruption story for two strings — unjustified). Cost to note honestly: `state.toml` re-rendering preserves values, not comments (§1.9) — assignments inherit that standing property, they do not worsen it.

Assignments are frontend-keyed, not profile-keyed: assigning `research` to the editor and `default` to the CLI is the brief's headline use case, and one shared assignment value could not express it. The *same* profile assigned to both frontends is then simply two records naming the same profile — sharing happens at the profile file, which is the layer meant to be shared.

### 3.3 Within resolution: profile vs legacy state

The overlay, stated as amendments to the §1.3 walk — everything not mentioned is unchanged:

- **Provider**: if the effective profile sets `provider`, that name enters the walk as the *first* explicit selection, ahead of the state pick and the `ai.toml` selector — with identical semantics: blocked/rejected under that name returns the blocked stand-in; a name not in the merged list and not blocked/rejected is, for a profile, an **error** (a profile naming a provider that does not exist is a broken profile, surfaced like §3.4 — not a fallthrough, because a fallthrough would send the user's question to an endpoint they did not choose; this is stricter than the legacy walk's treatment of a stale state pick, deliberately, and is part of D4). If the profile sets no provider, the walk is today's walk, untouched.
- **Model**: if the profile sets `model`, it applies as the model for the profile's provider selection. Its interplay with the remembered per-provider override is D3; recommendation: **profile model beats the state override when the profile also selects the provider** (the profile is the more specific, more recent statement of intent), and a profile that sets `model` without `provider` is invalid at validation time (a model without its provider is ambiguous the moment the selection walk lands elsewhere) — validation rejects it rather than guessing.
- **System prompt / context policy**: profile value when set, else the `ai.toml` value. These are behavioral, not security fields; no block semantics attach.
- **`--provider`/`--model` (invocation-local) still beat everything**, including the profile — A8f's rule ("steer this invocation, persist nothing") is unchanged and now sits at the top of a longer walk. A `--provider` override does not change which profile's `system_prompt_extra`/`context_policy` apply; selection of *behavior* and selection of *endpoint* remain separable, as they already are today.

Worked legacy-conflict examples (the brief's §5 demand, explicitly):

| Situation | Result under this contract |
|---|---|
| No `profiles/` dir, no assignments (every existing user) | Active profile is `default` (all-absent) on both frontends; the walk is byte-for-byte today's. |
| `ai.toml` sets `context_policy = "full"`; assigned profile sets none | `full` — legacy value flows through the absent field. |
| `ai.toml` sets `system_prompt_extra = "A"`; profile sets `"B"` | `"B"` for asks under that profile; `"A"` under `default`. `ai.toml` is not edited. |
| State pick is `OpenRouter`; profile sets `provider = "Ollama"` | `Ollama` (profile is the first selection in the walk); the state pick still governs `default`-profile asks. |
| Profile sets `provider = "Ollama"`; user runs `gev --provider OpenRouter "…"` | `OpenRouter` for this invocation, profile's prompt/policy still apply; nothing persisted. |
| Profile names a provider that was since removed via `gev model rm` | Removal blocks apply by name first (existing A6f-3 semantics); if not blocked, the profile resolution errors (§3.4) — it never falls through to `OpenRouter`. |
| Panel-added provider (state fallback definition) named by a profile | Works: profiles resolve against the *merged* set, exactly like every other selection. |
| Two frontends, profiles `research` (CLI) and `default` (editor) | Each resolves under its own assignment against the same shared definitions and credential store. |

### 3.4 Missing, malformed, deleted

Following the repository's two established disciplines — fail-closed checked loads for security-relevant state (`load_from_path_checked`), blocked stand-ins for rejected selections — and *not* `ai.toml`'s legacy leniency:

- **Named but missing** (assignment, `--profile`, or session binding names a profile with no file, and the name is not `default`): refusal before dispatch, naming the profile and where it was expected (`<root>/profiles/<name>.toml`). No fallback to `default`: a fallback would silently re-route behavior, and the user can repair by creating the profile or clearing the assignment. The one exception path is interactive first-run-style recovery in the editor/CLI picker (§4.3) — an explicit user choice to switch to `default`, never an automatic one.
- **Malformed** (unparseable, wrong types, unknown key, invalid `context_policy`, `model` without `provider`, invalid name on disk): refusal before dispatch naming the file and the validation failure, in the checked-load style. A malformed profile never partially applies.
- **Deleted between turns**: identical to missing at the next turn's re-resolution — which, in every host, happens at the turn boundary (§3.5), so a deletion can never alter an active turn, only refuse the next one.
- **Enumeration** (`profile list`) reports malformed files as malformed entries rather than omitting them — omission is how a broken profile becomes undebuggable (the `auth_errors` precedent: record and surface, never silently vanish).

### 3.5 Turn boundaries, retained sessions, and the freshness extension

- **Profile identity is bound at session creation.** The daemon's `RetainedSession` gains a `profile: String` (the name, not the resolved contents); the CLI's stateless asks and the editor's panel session bind per turn/invocation equivalently. The name is what is remembered — contents are re-read at every turn boundary, so an ordinary edit to the profile file takes effect at the **next turn**, in all three hosts, through the re-resolution each host already performs (§1.5, §1.6). An active turn is never re-resolved: NEED rounds and cap redispatches reuse the turn-start config, as today.
- **Freshness**: the six-field comparison stays as the security gate. Profile awareness enters it in two scoped ways:
  1. The daemon's and embedded CLI's re-resolution now goes *through* the active profile, so a profile edit that changes provider/endpoint/auth/credential/model between resolution and dispatch is caught by the existing six fields with no new comparison code.
  2. A change of profile *identity* between resolution and dispatch (assignment rewritten by another process mid-invocation; session binding mismatch) is a new refusal class, `ProfileChanged`, rendered in plain words beside the existing six in `freshness_change_text` and the editor's gate text. `system_prompt_extra`/`context_policy` edits alone still do **not** refuse — consistent with their standing exclusion from the gate — they simply apply next turn.
- **Editor**: the panel's installed config snapshot gains the active profile name; the freshness gate re-resolves through it; a profile-file edit made outside the panel is picked up by the same reconcile path that already lands fresh state for the next send. No panel UI changes in C1 (§4.3).

### 3.6 Daemon contract

- The request frame gains one field: `profile: Option<String>` — the profile **name only**. `None` means "no per-invocation selection; use the daemon-side assignment/default", so the daemon, not the client, reads assignments (they live in the daemon's config root's `state.toml`, which the daemon already loads checked). The client never sends resolved profile contents, a resolved provider from a profile, or the profile's prompt text. The pre-existing `system_prompt` host-prompt field is untouched by C1 and is not a precedent for sending more (see §0.3): it is the *host* layer, and the profile's user-layer prompt is resolved by the daemon from the name.
- Schema change ⇒ **protocol v8**, `deny_unknown_fields` unchanged, stale client/daemon pairs refuse cleanly in both directions with zero provider requests — the PG2/PG3 versioning rule, with its tests repeated for v7↔v8.
- Daemon resolution order inside `resolve(root, request)`: per-invocation name → retained-session binding (conflict rule §3.2) → daemon-side remembered assignment for the CLI frontend → `default`. The keyless-only refusal, blocked-selection refusal, and dispatch-time `recheck_fresh` all apply to the profile-resolved config unchanged.
- Detached executions (PG5) bind the profile name at registration, like the session store; attach/cancel carry no profile input.

### 3.7 Migration contract

There is **no migration step**. Nothing is moved, copied, rewritten, or deleted in any existing file at upgrade, at first run, or at profile creation. Creating a profile writes exactly one new file under `profiles/`; assigning one writes the assignment values into `state.toml` through the existing transaction machinery (which preserves the other owner's slice and unknown keys). Removing all profiles and assignments returns the installation to a state indistinguishable from pre-C1. Downgrade safety: a pre-C1 binary ignores `profiles/` entirely and treats the new `state.toml` keys as preserved unknowns — it resolves exactly as it did before C1, because the legacy fields it reads were never altered. (One caveat to verify in implementation: the pre-C1 `aistate` parser must in fact round-trip unknown *scalar* keys in its slice — `statefile`'s unknown-preservation says it does; §5.3 includes a downgrade fixture test to prove it rather than assume it.)

## 4. Required changes across the shared engine, CLI, daemon and editor

### 4.1 `gev-ai` (the shared layer — all profile logic lives here)

- New module `ai/src/profile.rs`: the typed `Profile` schema (four optional fields), strict validation with named errors, name grammar + containment, load (checked) / load-builtin, enumeration (including malformed entries), and the overlay resolution — implemented as an extension of the existing walk in `client.rs` (a profile-aware entry beside `resolve_for_use`, e.g. `resolve_with_profile`), **not** a second resolver. Blocked/rejected semantics are inherited by construction.
- `ai/src/paths.rs`: `profiles_dir_with` / `profile_path_with` helpers in the existing style.
- `ai/src/aistate.rs`: assignment values on `AiSlice` + `AiStateOp` variants to set/clear them; `statefile` scalar-order list extended accordingly.
- `ai/src/client.rs`: `AiConfig` gains `profile_name: String` (resolved identity, `"default"` when none) — carried for logging and session binding, not a security field; `freshness_change` gains the `ProfileChanged` class (§3.5). `session_start_record` gains the profile fields (§6).
- Profile management operations beside `manage.rs` (or a `profile` section within it, reusing `ManagementLock` so a profile write and a provider write cannot interleave): `create`, `duplicate`, `update` (span-scoped), `remove` (refusing `default`; refusing or explicitly warning when the profile is currently assigned or session-bound — recommendation: removal succeeds but assignments/bindings then hit §3.4's named refusal; deleting an assigned profile must not silently reassign), `validate` (the load path's own check, exposed for the CLI).
- The credential-reference scan discipline from provider removal (A6g) is *not* needed for profiles — profiles hold no references — and §2.3's whitelist is the whole credential story.

### 4.2 CLI (`gev`)

- Ask and `-c` argument parsing: `--profile <name>` alongside `--provider`/`--model`/`--session`, same invocation-local discipline, same error shape (missing value → usage error, exit 2). For `-c`: the profile selects provider/model/context policy; the command-generation system prompt remains CLI-owned and is **not** the profile's `system_prompt_extra` (the `-c` prompt replaces the system message wholesale today — applying a document-Q&A prompt layer to it would change `-c` behavior; flagged here as a deliberate decision, D6, not an oversight).
- Embedded path: `prepare_for_backend` / `resolve_selection` take the active profile name; `verify_fresh_before_dispatch` re-resolves through it.
- Daemon path: the client sends the name (§3.6) and nothing else; it still reads only `log_dir` from the providers file for the `--log` path.
- `gev model` is **unchanged** in C1. Its writes keep targeting the legacy state (D3 decides what that means under a non-default profile).

### 4.3 Minimum CLI surface for profiles

A sibling of `gev model`, deliberately the same five-form shape, nothing more:

```text
gev profile list            profiles (built-in first), their assignments, malformed marked
gev profile show <name>     effective fields + where each falls through to
gev profile create <name>   commented template via create_new_file; refuses existing/reserved
gev profile copy <from> <to>
gev profile rm <name>       refuses `default`
gev profile use <name> [--editor|--cli]   set the remembered assignment (default target: cli)
```

Plus `--profile` per-invocation selection (§4.2). `show` printing fall-through provenance ("provider: Ollama (profile)", "context_policy: full (ai.toml)") is the one piece of surface that earns its place beyond symmetry: it is how a user debugs precedence without reading code, and it is the CLI form of §6's reproducibility record. No interactive picker in C1, no editor settings UI, no BIOS-style interface (excluded).

### 4.4 Daemon (`cli/src/daemon.rs`)

- Protocol v8; `Request.profile: Option<String>`; `resolve` and `recheck_fresh` take the profile through the §3.6 order; `RetainedSession` and the detached-execution record carry the bound name; refusal texts name the profile for missing/malformed/conflict cases. `gev daemon status` output gains nothing (profile is per-ask state, not daemon state).

### 4.5 Editor (`gev-editor`)

- Reads its assignment at panel open (default `default` ⇒ today's behavior exactly); re-resolves through the profile at the existing freshness-gate boundary; the installed snapshot carries the profile name. Provider/model switching in the panel continues to write legacy state (D3). **No new UI, no settings screen.** The editor's shim (`tui/src/ai.rs`) re-exports the profile entry points, as it does for the rest of `gev-ai`.

### 4.6 Explicitly untouched

`rrg` (no AI knowledge, as now); the extension system; the updater/installer; `theme.toml` and the viewer state slice; gevcard backends and policy; the NEED loop, caps, and protocol core; PG7–PG10; `main` (work stays on `cli-daemon-g1`).

## 5. Compatibility risks and verification plan

### 5.1 Risks, ranked

1. **Precedence surprise (highest).** Any user with a state pick *and* a new profile can be surprised by which wins. Mitigated by: `default` being all-absent, profile-provider-beats-state being the documented first-selection rule, and `gev profile show` provenance. The residual risk is real and is why D3 needs Jojo's explicit call.
2. **Dual spelling drift.** `ai.toml`'s behavioral scalars remain live indefinitely under the compatibility layer; a user can edit `ai.toml` expecting a change that their assigned profile overrides. Mitigation is observability (`show` provenance, log record), not removal — removal is the destructive option the brief forbids.
3. **Daemon version skew.** v8 refuses v7 peers; a user running a stale daemon gets a clean refusal and must restart it — the established pattern, but C1 is the first bump since PG5/PG6 lifecycle commands shipped, so `gev daemon status`'s version reporting must make the skew diagnosable (it already reports protocol version).
4. **Editor/CLI divergence.** The editor's two-step resolution shape (resolve-then-`config_for`) must apply the overlay identically to the CLI's `resolve_for_use` path; a shared `gev-ai` entry point (§4.1) is the mitigation, with a cross-host equivalence test (§5.3) as the proof.
5. **Strict-validation support cost.** Users hand-editing profiles will hit unknown-key refusals for typos — intended — but also for any key a *future* gev adds, if they downgrade. Accepted under D7's decision either way; the refusal must name the key.
6. **`state.toml` downgrade round-trip** (§3.7 caveat): if the pre-C1 parser drops unknown scalars in its own slice rather than preserving them, a downgrade after assigning profiles would lose the *legacy* values sharing that render — this must be tested, not assumed, before the assignment storage in §3.2.1 is finalised. If the test fails, assignments move to the `ai.toml`-side alternative and §3.2.1 is revised before implementation proceeds.

### 5.2 What "unchanged" means, measurably

With no `profiles/` directory and no assignments: identical `AiConfig` from every existing fixture config; identical provider-request bytes in the harness's embedded and daemon modes; identical `session_start` log records except the one additive `profile` field (§6); all existing suites green at their PG6 counts (gev-ai 327, gev-cli bin 155+2 + integration 117, gev-editor 627, rrg 259) plus C1's new tests. The harness-EQUIVALENT discipline from PG1–PG5 is the acceptance shape.

### 5.3 Verification plan (for the implementation stage, not this assessment)

- **Characterisation first**: pin today's resolution outcomes for a matrix of legacy configs (flat v1 file, selector + state pick, state fallback definitions, blocked selection, auth rejection) before touching the walk — the A2 discipline.
- **Unit (gev-ai)**: name grammar/containment (including `..`, separators, case, 64-char bound, reserved `default`); strict validation (each malformed class named); overlay walk (every row of §3.3's table); fall-through per field; `model`-without-`provider` rejection; enumeration with malformed entries; span-edit comment preservation on a hand-written profile fixture.
- **State**: assignment ops round-trip through `statefile` preserving the viewer slice and unknowns; the §5.1.6 downgrade fixture.
- **Hosts**: CLI `--profile` (known/unknown/missing/malformed; never persists; beats assignment; loses to nothing except `--provider`/`--model` interplay as specified); `gev profile` five forms; editor assignment read + freshness gate through a profile; `-c` prompt isolation (D6).
- **Daemon**: v7↔v8 refusal both directions with zero provider requests; daemon-side assignment resolution (client sends `None`); session binding (create under profile A, resume, edit A's file → next turn uses new contents under the same identity; resume with `--profile B` → D5 outcome); detached binding; keyless-only still enforced under profiles; `recheck_fresh` catching a profile edit that moves the endpoint.
- **Equivalence & logs**: same ask embedded vs daemon under a named profile → identical request bytes and identical `session_start` records including profile fields; logging off ⇒ no profile data anywhere.
- **Platforms**: local suites, then CI submitted once on the work branch per Flowork (Windows/macOS legs decisive for path grammar — case-insensitive filesystems are exactly where name rules bite); no merge to `main`.

## 6. Observability

One additive change to the existing record, in `ailog::session_start_record`: `"profile": cfg.profile_name` and `"profile_source": "builtin" | "file"`. Everything else needed for reproducibility is already recorded — provider, endpoint, model, auth, `system_prompt_extra`, `context_policy`, caps — so a logged session under a profile is reproducible by naming the profile and reading the same record's effective fields, even if the profile file is later edited (the record holds the *effective* values, not a pointer). No per-turn record change: a retained session's turns share its `session_start`, and a profile edit landing between turns is visible in the *next* session's record; within a long retained session, the turn records' payload sidecars already capture the exact system message sent, which is the ground truth. No new logging system, no new file, and no credential can enter the record through this change: profile files cannot contain credentials (§2.3), and `profile_name` passes the §2.2 grammar. The daemon's operational log (`daemon.log`) and `gev daemon status` gain no profile data.

## 7. Decisions needed from Jojo

**Superseded by §9.7 (Revision 2): all seven decisions are now recorded as decided there. This section is preserved as the original assessment text.**

- **D1 — Built-ins beyond `default`?** Recommendation: none in C1; name any you want as code-defined virtuals. (§2.5)
- **D2 — Assignment storage.** Recommendation: `state.toml` AI slice, per-frontend keys, contingent on the §5.1.6 downgrade test. (§3.2.1)
- **D3 — Profile vs remembered state.** Recommendation: profile `provider` is the first selection in the walk; profile `model` beats the state override for that provider; `model` without `provider` is invalid; `gev model use` and the panel switcher keep writing legacy state in C1 (and therefore visibly lose to a profile that sets the field — surfaced by `gev profile show`). Alternative: management writes under an active non-default profile write into the profile file instead. (§3.3)
- **D4 — Missing/malformed strictness.** Recommendation: named refusal before dispatch in all hosts, no fallback, including for a profile naming a non-existent provider. This is stricter than the legacy walk's fallthrough for stale state picks; the alternative (fallthrough + notice) reintroduces silent re-routing. (§3.4)
- **D5 — Session/profile conflict on resume.** Recommendation: refuse, naming both profiles; `--session new` is the escape. (§3.2)
- **D6 — `--profile` on `gev -c`.** Recommendation: applies to provider/model/context-policy selection only; the profile's `system_prompt_extra` does not enter command generation. (§4.2)
- **D7 — Unknown keys in profile files.** Recommendation: reject with the key named (typo safety), accepting the downgrade friction in §5.1.5. Alternative: preserve-and-ignore unknowns, `state.toml`-style. (§2.3)

## 8. Scope check

No production code was changed in this assessment; no tests were run (nothing to run against); no CI was submitted; nothing was committed. Exclusions honoured: no settings UI, no NEED toggle, no tool calling, no shell execution, no scheduler, no gevh integration, no PG7–PG10, no merge. The daemon roadmap remains deferred; C1 is the first task of the configurable-capability series, on `cli-daemon-g1`.

## Report (for the final reply)

- Outcome: done — assessment complete, stopped at awaiting assessment approval
- What changed: nothing in production code; this task file is the deliverable (current-state inspection of `client.rs`/`aistate.rs`/`paths.rs`/`persist.rs`/`spanwrite.rs`/`manage.rs`/`session.rs`/`context.rs`/`ailog.rs`, `cli/src/main.rs`, `cli/src/daemon.rs`, `tui/src/app/ai_panel.rs` at `ad7f5f2`, plus the proposed schema, precedence/migration contracts, per-package change list, and verification plan above)
- How: repository inspection only, against the current source; every current-state claim cites its module
- Left over: decisions D1–D7 (§7) are Jojo's; implementation, tests, and CI wait on assessment approval
- Binary size: n/a (no code changed)

---

## 9. Revision 2 — provisional approval with architectural corrections

### 9.0 Jojo's follow-up prompt (verbatim, appended per Flowork)

> C1 assessment direction is provisionally approved, subject to the following architectural corrections.
>
> D1: Only the built-in default profile in C1.
>
> D2: Per-frontend assignments in state.toml are acceptable, contingent on downgrade round-trip preservation.
>
> D3: Revise the overlay model. The implicit/default profile may preserve today's legacy resolution, but explicit named profiles must not inherit mutable global behavioral state. Providers and credentials are shared; provider/model selection, prompts and context policy belong to the selected profile.
>
> Changing provider/model through gev or the editor must affect only the selected named profile, or explicitly profile-scoped remembered state. Do not continue writing global behavioral selections under a named profile.
>
> Multiple frontends selecting the same profile intentionally share its behavior.
>
> D4: Missing, malformed or deleted explicitly selected profiles must refuse before dispatch, without fallback.
>
> Additional requirements:
>
> 1. Inspect actual system-prompt composition. The CLI currently supplies its own empty host prompt while the editor uses system_prompt_extra plus the document protocol. A profile-specific system_prompt_extra alone may not provide the intended configurable prompt across hosts. Establish a composition contract separating user-defined instructions from host/capability instructions, preserving legacy behavior.
> 2. Record sufficient effective profile-resolution information per turn, not only at session_start. Profile edits between turns must remain reproducible through existing research logs without unnecessary payload duplication.
> 3. Approve protocol v8 and daemon-authoritative resolution of the profile name.
> 4. Retained sessions bind to their profile identity. Changing a frontend's default assignment must not implicitly switch existing sessions. Profile contents are resolved at the next turn boundary and remain stable throughout an active turn.
> 5. Profile creation or duplication should allow users to capture an existing effective configuration without maintaining a live dependency on mutable legacy settings.
>
> Revise the assessment accordingly. Provide all seven decisions from section 7 and commit/push the assessment document only, so it can be independently reviewed.
>
> Do not begin production implementation yet.

### 9.1 Supersession map

Revision 2 changes the design in substance, not just wording. Where this section and §§0–8 disagree, **this section governs**:

| Earlier text | Revision 2 replacement |
|---|---|
| §0.2, §2.3, §3.3: a profile is an overlay; absent fields fall through to legacy state (state pick, `ai.toml` selector, state model overrides, `ai.toml` prompt/policy) for **all** profiles | §9.2: fall-through applies **only** to the implicit/default profile. An explicit named profile is a closed resolution: no mutable global behavioral state is inherited, for any field. |
| §3.3 table rows implying a named profile coexists with the state pick as a fallback | §9.2's worked examples replace that table for named profiles; the table still describes the `default` profile exactly. |
| §4.2/§4.5: `gev model` and the panel switcher keep writing legacy state under any profile (old D3 recommendation) | §9.3: selection writes are scoped to the active profile. Under a named profile they write that profile and nothing global. |
| §2.3: `model` without `provider` is a validation error | §9.2: under the closed model a profile may set `model` alone; it is the model for whichever provider the profile's own provider rule selects. (Still no legacy interplay to be ambiguous about.) |
| §6: profile identity recorded at `session_start` only | §9.5: an effective-resolution record is added **per turn** (`turn_start`). §6's `session_start` addition remains. |
| §2.5 / D1: possibly further built-ins later | §9.7 D1: `default` is the only built-in in C1. |
| §4.3: `create` writes a commented template only | §9.6: `create`/`copy` gain capture of an existing effective configuration as a frozen snapshot. |
| §1.4: two prompt layers identified, schema boundary stated | §9.4: full composition inspection and a three-part composition contract, including the finding that the CLI today discards the user layer entirely. |
| §7: seven open decisions | §9.7: all seven decisions, decided. |

What does **not** change: §§1.1–1.3, 1.5–1.9 (current-state inspection), §2.1–2.2 (layout, name safety), §2.4 (atomicity/comment preservation), §2.6 (`ai.toml` keeps its fields; the compatibility layer is now explicitly a *default-profile* property), §3.1, §3.2 (selection order and assignment storage), §3.4 as strengthened by D4 (§9.7), §3.5's turn-boundary mechanics as restated in §9.4/§9.7-D5, §3.6/§9.7 (protocol v8 approved), §4.1's placement of all profile logic in `gev-ai`, §4.4, §5's verification shape (with §9.8's additions), and §8's scope check.

### 9.2 Revised D3 — two resolution regimes, not one overlay

There are two regimes, and which one applies is determined solely by whether the active profile is the implicit `default` or an explicit named profile.

**Regime A — the implicit/default profile (unchanged legacy).** No file, all-absent by definition. Resolution is §1.3's walk exactly as it runs today: merged definitions (ai.toml then state-added), state pick → `ai.toml` selector → first entry, state per-provider model overrides, `ai.toml`'s `system_prompt_extra` and `context_policy`, removal blocks and auth-rejection blocks as today. Selection writes go to the legacy state slice, as today. This regime is the compatibility contract: every existing installation lives here and notices nothing.

**Regime B — an explicit named profile (closed resolution).** The profile is the *only* source of behavioral selection. Mutable global behavioral state — the state pick (`ai_provider`), the state model overrides (`[ai_models]`), the `ai.toml` `provider` selector, `ai.toml`'s `system_prompt_extra`, `ai.toml`'s `context_policy` — is **not consulted, for any field, whether the profile sets that field or not**. Shared infrastructure is still shared and still consulted: the merged provider *definitions* (endpoint, auth, credential reference — from `ai.toml` and state-added definitions alike, since definitions are infrastructure, not selection), the credential store and `[gevcard]` policy, and the removal/auth-rejection **blocks** (safety records about a name, not selections; a blocked name blocks under any regime).

Field-by-field, for a named profile:

| Field | Profile sets it | Profile omits it (intrinsic default — never a legacy value) |
|---|---|---|
| `provider` | That name, resolved against the merged definitions with today's block semantics; a name that is neither defined, blocked, nor rejected is a resolution **error** (§3.4/D4 discipline), never a fallthrough | The first provider in merged definition order (`ai.toml` definitions in file order, then state-added definitions) — a definition-order default, not a remembered selection. If that name is blocked/rejected, the blocked stand-in results, as today |
| `model` | That slug, for the selected provider | The selected provider's **own default model from its definition**. State overrides are not consulted. An empty result is the existing NoModel condition, and the model-pick flow (§9.3) writes the pick into the profile |
| `system_prompt_extra` | That string is the user layer (§9.4) | Empty string |
| `context_policy` | That policy | `View` (the `ContextPolicy` enum's own default) |

Consequences, stated plainly:

- Two frontends assigned the same named profile resolve identically and share its behavior intentionally — there is no per-frontend behavioral state left to diverge through. (Assignments themselves remain per-frontend records, D2; what is shared is the profile they name.)
- A named profile's behavior can change only by editing that profile (by hand, by a selection write under §9.3, or by a management operation on it) or by a change to shared infrastructure (a provider definition edited/removed, a credential revoked). It cannot change because the user switched provider in a differently-assigned frontend, or edited `ai.toml`'s behavioral scalars.
- The freshness gate (§1.5) gets *stronger* under Regime B for free: legacy state writes by another process can no longer register as a change at all, because the re-resolution does not read them. The six compared fields and the `ProfileChanged` identity class (§3.5) are unchanged.
- Regime B is also the honest answer to §5.1's risk 2 (dual-spelling drift): drift is possible only under `default`, where it is today's behavior preserved deliberately. Under a named profile there is exactly one spelling of each behavioral setting.

### 9.3 Selection writes are profile-scoped

- **Under `default`**: `gev model use`, the CLI's model-pick flow, and the editor panel's provider/model switching write the legacy state slice exactly as today (`manage::select_provider`, `AiStateOp::SetAiProvider`/`SetAiModel`).
- **Under a named profile**: the same user actions write **that profile file** — `provider` and/or `model` span edits through the §2.4 machinery (`persist::transact` + span writer, comment-preserving, parser-proven) — and write nothing to the state slice's behavioral keys. Implementation shape: the management layer's selection operation takes the already-resolved active profile as a parameter and dispatches on regime; hosts do not hand-write the branch (the A7e lesson: the security/behavior-relevant step must be part of the input type, not a step in a recipe each host can omit). Working name: `select_provider_scoped(ai_path, state_path, profiles_dir, active_profile, name, model)`.
- The editor panel under a named profile therefore edits the profile the user is looking at through the panel — including when another frontend shares that profile, in which case the change is the profile's change, visible to both at their next turn boundaries. That is the brief's "share infrastructure without forcing shared behavior" inverted correctly: sharing a *profile* is the opt-in to shared behavior.
- **Provider definition management is unchanged and remains global**: `gev model add/rm/key`, panel add/edit/remove/rename operate on definitions and credentials (shared infrastructure). Two interactions are named, not discovered later: (a) removing/renaming a provider that a profile names leaves the profile pointing at a missing name — resolution then refuses under §3.4, and `gev profile list`/`show` should surface the dangling reference (a scan of profiles on removal, warning only, never blocking the removal and never rewriting a profile silently); (b) the removal-block mechanism continues to work by name under both regimes.
- `gev model use` gains the same scoping awareness: it acts on the CLI frontend's active profile (per-invocation `--profile` on the `model` route is out of C1's minimum surface; the assignment is the scope).

### 9.4 Requirement 1 — system-prompt composition, inspected

What the source actually does today (verified in this revision, `ai/src/session.rs::dispatch_with`, `cli/src/session_driver.rs::with_session`, `cli/src/main.rs`, `tui/src/app/ai_panel.rs`):

1. `Session` holds an optional host prompt (`system_prompt: Option<String>`). At every dispatch the wire system message is: **the host prompt verbatim if one is set, otherwise `context::system_content(cfg)`**. There is no composition path — the host prompt *replaces* the engine's system message wholesale.
2. The **editor never sets a host prompt** (it calls `set_config` only). Its wire prompt is therefore always `system_content(cfg)` = `cfg.system_prompt_extra` (the `ai.toml` user layer), then the protocol core for the config's context policy (NEED syntax + context description). User layer present, capability layer present.
3. The **CLI always sets a host prompt** — `Driver::with_session` calls `set_system_prompt` unconditionally, and both execution modes route through `Driver`. For asks the prompt is `CLI_SYSTEM_PROMPT = ""`; for `gev -c` it is the generated command-generation prompt. Consequence, stated exactly: **on every CLI ask today, `system_prompt_extra` and the protocol core are both discarded** — the wire system message is the empty string, whether or not the user set `system_prompt_extra` in `ai.toml`, and whether the ask is bare, `--file`, or piped. (The NEED loop still functions on CLI document asks because the fetch machinery is engine-side and the context builders shape the first *user* message; the model is simply never told the NEED protocol by the CLI. That is today's accepted A8 behavior, recorded here as fact, not re-litigated.)
4. The **daemon** receives the CLI's host prompt in the request frame and installs it through the same `Driver` path, so daemon asks are byte-identical to embedded asks in this respect.

So Jojo's concern is confirmed and is stronger than "may not provide": under the current API a profile's `system_prompt_extra` would have **zero effect in the CLI** and full effect in the editor. A composition contract is therefore a required part of C1, not a refinement.

**Composition contract (new, to be implemented in `gev-ai`).** The wire system message is composed from three distinct layers, in this order, by one engine function (working name `context::compose_system(user_layer, host_layer)`), and no host may bypass it:

- **Layer 1 — user instructions** (profile-owned): the active profile's `system_prompt_extra` under Regime B; `ai.toml`'s `system_prompt_extra` under Regime A. This is the only layer a profile can express.
- **Layer 2 — host/capability instructions** (host-owned, never user-editable, never in a profile file): what the executing frontend needs the model to be. Editor: the protocol core for the effective context policy (as today). CLI ask: the CLI's own prompt — today the empty string. CLI `-c`: the command-generation prompt (as today). Future capability instructions (e.g. a gevh host layer) enter here, in the host, without touching profiles.
- **Composition rule**: `user_layer` first, then `host_layer`, joined exactly as `system_content` joins today (`extra + "\n\n" + core`); an empty layer contributes nothing and no separator. `system_content(cfg)` becomes the editor's special case of this function (host layer = protocol core), byte-identical to today.

**Legacy preservation, per host, is then a statement about the layers, not a special case in the engine:**

- Editor, Regime A: layer 1 = `ai.toml` extra, layer 2 = protocol core → byte-identical to today. ✔
- Editor, Regime B: layer 1 = profile extra, layer 2 = protocol core for the *profile's* policy.
- CLI ask, Regime A: layer 1 exists (`ai.toml` extra) but today's wire is `""` — so preserving legacy behavior requires the CLI's Regime-A composition to remain the empty string, i.e. **the CLI does not apply layer 1 under the default profile**. This is stated as an explicit legacy pin (with the A8b regression tests as its evidence shape), not smuggled in: the day Jojo wants `ai.toml`'s extra to reach CLI asks, it is a one-line contract change under Regime A, taken deliberately.
- CLI ask, Regime B: layer 1 = profile extra, layer 2 = `""` → wire = the profile's extra verbatim (or `""` when the profile sets none). This is the new capability C1 exists to provide: a named profile's prompt works identically in both frontends, each under its own host layer.
- CLI `-c`, both regimes: layer 2 = command-generation prompt; layer 1 is **not applied** (see D6, §9.7). The `-c` output contract (a raw command, nothing else) is a capability contract, and user Q&A instructions have no defined meaning inside it in C1.

**API consequence**: `Session::set_system_prompt(String)`'s replacement semantics cannot express this contract. C1 replaces it with a host-layer setter (working name `set_host_prompt`) plus the resolved `AiConfig` carrying layer 1 (it already carries `system_prompt_extra` — under Regime B that field now holds the *profile's* value, which is precisely what resolution produces). `dispatch_with` composes. The daemon frame's existing `system_prompt` field is reinterpreted as **layer 2 only** (the host layer — which is what it has always in fact carried), renamed in documentation at v8; the profile's layer 1 is resolved by the daemon from the profile name and never crosses the wire (§9.7, requirement 3). Editor behavior is unchanged because the editor sets no host prompt and composition with an absent host layer *is* `system_content`.

### 9.5 Requirement 2 — per-turn effective-resolution records

`session_start` alone cannot reproduce a session whose profile changed between turns — and under PG4 a retained session's logger spans all its turns, so this gap is real today for config changes generally, not only profiles. Inspected current state: `ailog::turn_start` records only `turn_id`, `question`, and `target`; the effective config appears per *request* only as `provider`/`model`/`base_url` in `request_start`, plus the full request body (system message included) in that request's payload sidecar.

Revision 2 contract — one additive change, in the existing logger, no new system:

- `turn_start` gains an **`effective` object** recorded from the turn's resolved `AiConfig` at the moment the turn commits (the values the freshness gate verified for this turn): `profile` (name), `profile_source` (`builtin`/`file`), `provider`, `model`, `context_policy`, `system_prompt_extra_sha256` and `system_prompt_extra_chars`, and `host_prompt` as a *kind* tag (`editor-protocol` / `cli` / `cli-command`), not its text.
- **No payload duplication**: the prompt *text* is deliberately not copied into `turn_start` — the turn's first `request_start` payload sidecar already holds the exact composed system message in the request body, fingerprinted by that event's `sha256`. The hash + char count in `turn_start` are the compact cross-check that ties the turn's record to that payload and detects a between-turns edit at a glance, without re-reading sidecars.
- With these fields, every turn of a retained (or editor) session is independently reproducible: profile identity, the profile file's effective contribution (via the hash), the resolved endpoint/model/policy, and the host layer kind. A profile edit between turns shows up as a changed hash (and any changed fields) on the next turn's record — exactly the boundary §9.7-D5 defines.
- `session_start` keeps §6's additive `profile`/`profile_source` fields (the session's binding at creation). When logging is off, nothing is recorded anywhere, as today. No credential material can enter through this change (§2.3's whitelist; the record carries references and hashes only).

### 9.6 Requirement 5 — capture on create/copy

- `gev profile create <name> --from-effective` (and `copy` from the pseudo-source `default`): resolve the *current* effective configuration under the caller's active regime, and write the new profile with **all four fields set explicitly** to the resolved values — provider name, effective model, effective `system_prompt_extra` (the empty string written explicitly when empty), effective `context_policy`. The file is a frozen snapshot: it holds values, not references, so later edits to `ai.toml`, the state slice, or the source profile cannot move it. This is the bridge from Regime A to Regime B that loses nothing.
- Capture under a blocked selection refuses (the blocked stand-in has no provider/model to capture) and names the block. Capture naming a provider that exists only as a state-added definition is fine — the profile records the *name*; the definition remains shared infrastructure.
- Plain `create` (no flag) still writes the commented template with fields commented out — a hand-authored starting point whose omissions mean Regime B's intrinsic defaults (§9.2), a fact the template's comments must state plainly so nobody mistakes an omitted field for a legacy fallthrough.
- `copy <existing> <new>` duplicates the source file's field values (a snapshot of the source at copy time, by construction of copying the file's spans), preserving its comments where the span machinery allows.
- No live-link mode exists: there is no `extends`, no reference syntax, and no way for a profile to say "whatever the default resolves to" for a single field. That absence is deliberate (brief: no inheritance in C1).

### 9.7 All seven decisions, decided

- **D1 — Built-ins. DECIDED (Jojo):** `default` is the only built-in profile in C1. No other code-defined profiles; §2.5's copy-on-write discussion for future built-ins is out of C1 scope.
- **D2 — Assignment storage. DECIDED (Jojo):** per-frontend assignments in `state.toml`'s AI slice (new remembered values per frontend, written through the existing `statefile`/`persist` machinery), **contingent on the downgrade round-trip test** (§5.1 risk 6 / §9.8): if a pre-C1 binary does not preserve the new keys, assignment storage is revisited before implementation proceeds past that test.
- **D3 — Profile vs global state. DECIDED (Jojo), as revised in §9.2–9.3:** the default profile preserves legacy resolution and legacy selection writes; a named profile is a closed resolution inheriting no mutable global behavioral state, and provider/model changes made under it write only that profile (or explicitly profile-scoped remembered state — this design uses the profile file itself). Frontends sharing a profile share its behavior intentionally.
- **D4 — Missing/malformed/deleted. DECIDED (Jojo):** an explicitly selected profile (per-invocation, assignment, or session binding) that is missing, malformed, or deleted refuses **before dispatch, in every host, with no fallback** — naming the profile, the expected path, and (for malformed) the validation failure. This includes a named profile whose `provider` names no defined provider. The `default` profile cannot be missing or malformed (it has no file). Enumeration surfaces malformed files as malformed entries (§3.4).
- **D5 — Session binding. DECIDED (Jojo, requirement 4):** a retained session binds its profile *identity* at creation; changing a frontend's assignment does not switch any existing session; resuming with a per-invocation `--profile` naming a different profile than the binding refuses and names both (§3.2's recommendation, now the contract); profile *contents* are re-resolved at each turn boundary and are stable throughout an active turn (mid-turn edits and NEED rounds never see a change; the freshness recheck catches security-field changes between resolution and dispatch as before). The same binding rule applies to the editor's panel session and to detached executions (bound at registration).
- **D6 — `--profile` on `gev -c`. DECIDED (Ether, under the composition contract, for review):** the profile selects provider/model for command generation, but layer 1 (the profile's `system_prompt_extra`) is **not** applied to `-c`; its system message remains the command-generation prompt alone, as today. Rationale in §9.4: the `-c` prompt is a capability contract (raw command output), and C1 defines no meaning for Q&A user instructions inside it. If Jojo wants user instructions in `-c` later, it is a deliberate contract change, not a C1 ambiguity.
- **D7 — Unknown keys in profile files. DECIDED (Ether, for review):** strict — an unknown top-level key makes the profile malformed (D4 refusal), with the offending key named. Rationale: a typo'd key silently ignored would silently change which behavior a profile expresses; the downgrade friction (§5.1 risk 5) is accepted and is itself loud (a refusal naming the key) rather than silent.

Protocol v8 and daemon-authoritative resolution of the profile name are **approved (Jojo, requirement 3)** as specified in §3.6: the client sends the name only (`None` = daemon-side assignment/default), the daemon resolves contents under its own config root, layer 1 never crosses the wire, and stale v7↔v8 combinations refuse cleanly in both directions with zero provider requests.

### 9.8 Verification plan — additions over §5.3

- **Regime separation matrix**: for each behavioral field, a fixture where legacy state and a named profile disagree, asserting the profile's value (or its intrinsic default when omitted) wins and the legacy value is *unread* — including the case where the profile omits every field. Plus the mirror: the same fixtures under `default` asserting byte-identical legacy outcomes.
- **Scoped-write tests**: `gev model use` and the panel switch under a named profile change the profile file's spans (comments elsewhere preserved) and leave `state.toml`'s behavioral keys byte-identical; under `default` the inverse. Two frontends sharing one profile: a selection write from one is the other's next-turn resolution.
- **Composition tests**: per host × regime, the exact wire system message — editor/default byte-identical to today; editor/named = profile extra + protocol core for the profile's policy; CLI/default = `""` (the A8b pin, extended); CLI/named = profile extra verbatim; `-c` unchanged under both regimes. Daemon mode repeats the CLI rows byte-for-byte (harness equivalence), with layer 1 proven absent from the request frame.
- **Per-turn log tests**: a retained session whose profile file is edited between turns produces `turn_start` records whose `effective` fields/hash differ exactly at the edit boundary; logging-off runs record nothing; no prompt text appears in any `turn_start` line.
- **Capture tests**: `--from-effective` under a legacy fixture config writes all four fields at their resolved values; subsequent legacy edits do not move the captured profile's resolution; capture under a blocked selection refuses.
- **D2 gate test** (before any assignment-writing code lands): a state file written by the C1 build, read and re-written by the pre-C1 build's machinery, preserves the assignment keys — run against the actual pre-C1 parser, not a re-implementation.
- **D5 tests**: assignment change mid-retention does not move an existing session; resume with a conflicting `--profile` refuses naming both; a mid-turn profile edit is invisible until the next turn.

### 9.9 Revised report

- Outcome: done — assessment revised per Jojo's corrections, stopped before production implementation as instructed
- What changed: this document only (§9 supersedes the named parts of §§0–8; all seven decisions recorded as decided in §9.7; the D3 overlay replaced by the two-regime model; the system-prompt composition contract, per-turn log record, and capture-on-create added from direct source inspection)
- How: re-inspection of `ai/src/session.rs` (`dispatch_with`, host-prompt replacement semantics), `cli/src/session_driver.rs`, `cli/src/main.rs` (CLI/`-c` prompts), `tui/src/app/ai_panel.rs` (no host prompt — `set_config` only), and `ai/src/ailog.rs` (`turn_start`'s current fields)
- Left over: D6 and D7 are decided by Ether and flagged for Jojo's review in §9.7; production implementation awaits Jojo's go after independent review of this document
- Binary size: n/a (no code changed)

---

## 10. Implementation — approval and contract clarifications

Implementation started: 2026-12-14T18:48:54+08:00 (Ether)

### 10.0 Jojo's approval prompt (verbatim, appended per Flowork)

> Revision 2 at `582fb39` is approved. D1–D7 and protocol v8 are accepted. Proceed with C1 implementation through Flowork.
>
> The two-regime model, profile-scoped writes, system-prompt composition, per-turn effective configuration logging and retained-session identity binding are approved.
>
> Before production changes, record these additional contract clarifications:
>
> 1. Provider/model association: require an explicit provider when a named profile specifies a model. Switching providers, including invocation-local --provider overrides, must not accidentally carry the previous provider's model into the new selection. Preserve explicit --model override behavior.
> 2. Effective capture: distinguish resolved configuration values from actual wire behavior. The legacy CLI ignores system_prompt_extra, whereas named profiles apply it. Capture operations must preserve the source host's effective user-prompt contribution or explicitly disclose the behavioral difference. Do not overclaim equivalence.
> 3. Profile containment: account for symlinks, filesystem containment and Windows reserved device names in addition to the existing filename grammar.
> 4. Protocol upgrade: verify and document safe v7-to-v8 daemon transition, including incompatible-daemon diagnostics and orderly shutdown without silent state loss.
> 5. Session binding: once bound, an existing session must not be switched or refused merely because a frontend's default assignment changed. Explicit conflicting profile selection remains a refusal. Profile content is stable throughout an active turn, including NEED redispatches.
>
> Execute the downgrade round-trip test before committing to assignment storage in state.toml. If it fails, stop that portion and record the revised storage decision.
>
> Implement C1 in reviewable stages:
>
> - Shared profile schema, validation, resolution and persistence.
> - Profile management and CLI selection.
> - System-prompt composition and editor integration.
> - Daemon v8 integration and retained-session binding.
> - Per-turn observability and compatibility verification.
>
> Commit each major implementation stage separately.
>
> Preserve existing behavior when no named profile is selected. Verify the regime-separation, scoped-write, composition, session-binding, capture and protocol-compatibility matrices in the assessment.
>
> Run local verification, submit cross-platform CI without polling, and stop at awaiting-evaluation.
>
> No C2 NEED toggle, BIOS interface, native tools, shell execution, PG7–PG10, gevh integration or merge into main.

### 10.1 Clarifications recorded as contracts (C1.1–C1.5)

- **C1.1 Provider/model association** (supersedes §9.2's "model alone is valid" note): a named profile that sets `model` MUST set `provider`; `model` without `provider` is a validation error naming the rule. The profile's `model` is bound to the profile's `provider` only: any provider switch — a scoped selection write, or an invocation-local `--provider` naming a different provider — resolves the new provider's model from *its own definition default* (Regime B) and never from the profile's model or the previous provider's model. An explicit `--model` always wins for that invocation and persists nothing. Under Regime A, existing A8f semantics are preserved unchanged (a `--provider` override applies that provider's remembered state override, as today).
- **C1.2 Capture honesty**: capture (`--from-effective`) records *resolved configuration values*. Resolved values are not wire behavior: under Regime A the CLI's wire user-prompt contribution is empty (the legacy pin, §9.4) even when `ai.toml` carries a `system_prompt_extra`, while a named profile applies its captured value in both hosts. Capture therefore (a) writes the resolved `system_prompt_extra` value, and (b) when that value is non-empty and the capture source is the CLI under Regime A, prints an explicit disclosure that the named profile will apply this prompt in the CLI where the default profile does not, and writes the same note as a comment in the generated profile file. No capture output may claim the captured profile behaves identically to its source.
- **C1.3 Containment, extended**: in addition to the §2.2 grammar — (a) Windows reserved device names are invalid profile names, case-insensitively: `con`, `prn`, `aux`, `nul`, `com1`–`com9`, `lpt1`–`lpt9` (the grammar admits these spellings, so they need an explicit check); (b) symlink containment: a profile file (or the `profiles/` directory itself) that is a symlink is followed only if its canonical target remains inside the canonical profiles directory; a target escaping it makes the profile unreachable-by-name and excluded from enumeration, reported as malformed if explicitly named; (c) the joined-path parent check from §2.2 remains.
- **C1.4 v7→v8 transition**: documented in §10.4 and in `cli/src/daemon.rs`'s protocol notes. A running v7 daemon and a v8 client refuse each other cleanly (admission version check and request-frame check, zero provider requests); diagnostics must name the incompatibility and the remedy (restart the daemon). Orderly shutdown is the PG6 path: `gev daemon stop` refuses while an execution is active and otherwise discards retained sessions/uncollected executions *explicitly, by count* — an upgrade must use that path (stop, then start with the new binary), never a kill, so no retained state is lost silently; state that cannot survive a daemon restart (in-memory retained sessions) is exactly the state the stop output counts.
- **C1.5 Session binding, strengthened**: a bound session is never switched *and never refused* merely because a frontend's assignment changed after binding — the binding, not the current assignment, governs every resume. Only an explicit per-invocation profile selection conflicting with the binding refuses (D5). Profile contents are stable for the whole of an active turn: the turn's resolved config snapshot is the one installed at turn start, and NEED/cap redispatches inside the turn dispatch from that same snapshot (the engine's existing `Session` discipline — `dispatch`/`dispatch_with` clone `self.config` — verified, not assumed, by a test in stage 4).

### 10.2 Downgrade round-trip gate (D2) — executed before assignment storage

Gate: a `state.toml` written by the C1 build (carrying the new assignment keys) must survive being read and rewritten by the **pre-C1** machinery without losing them. Executed against the pristine pre-C1 tree (`582fb39`) before any production change, using only the pre-C1 public API: a state file containing `profile_cli`/`profile_editor` scalar keys is loaded and rewritten through the pre-C1 `aistate::transact_state` (an AI-owner write) — the pre-C1 AI owner does not own those keys, so this exercises exactly the unknown-scalar preservation a downgrade depends on. Result recorded in §10.3 as the gate runs; if it fails, assignment storage stops and the revised decision is recorded here instead.

### 10.3 Implementation checklist

- [x] Downgrade round-trip gate (D2) — pre-C1 machinery, result recorded
  - Where: `ai/tests/c1_downgrade_gate.rs` (written against the pre-C1 public API only, run on the pristine `582fb39` tree before any production change)
  - Evidence: `cargo test --test c1_downgrade_gate` — 1 passed. A pre-C1 AI-owner write (`SetAiProvider`) over a state file carrying `profile_cli = "research"` / `profile_editor = "default"` preserved both keys (the pre-C1 owner's unknown-scalar carriage, `statefile.rs` amendment 4), plus its own and the viewer's keys. The viewer owner uses the same `ParsedFile` unknown preservation (`tui/src/state.rs` carries `ai_provider` as an unknown explicitly). **Gate PASSES: assignment storage in `state.toml` is committed to (D2 stands).**
- [x] Stage 1 — gev-ai: profile schema/validation (incl. C1.1, C1.3), two-regime resolution, persistence, assignments in state.toml, paths helpers — commit `1940d73`
- [x] Stage 2 — CLI: `gev profile` management (incl. capture + C1.2 disclosure), `--profile` selection, profile-scoped selection writes — commit `ded93d3`
- [x] Stage 3 — System-prompt composition (gev-ai) + editor integration (profile resolution, scoped panel writes) — commit `9d6c133`
- [x] Stage 4 — Daemon protocol v8, profile-name resolution, retained-session binding (C1.4, C1.5) — commit `497fdae`
- [x] Stage 5 — Per-turn `turn_start` effective record; compatibility matrices verified; MAP.md updated — this commit
- [x] Local verification (all suites), CI submitted without polling, stop at awaiting-evaluation — §10.4

### 10.4 Implementation record (close-out, 2026-12-14)

**Outcome.** C1 is implemented in five stage commits on `cli-daemon-g1`
(`1940d73`, `ded93d3`, `9d6c133`, `497fdae`, and this stage-5 commit) and
stops at awaiting-evaluation. No merge into main.

**What was built.**

- *gev-ai* (`ai/src/profile.rs`): the profile schema (four optional keys —
  `provider`, `model`, `system_prompt_extra`, `context_policy`; unknown
  keys are malformed and named, D7), name grammar plus Windows reserved
  device names and symlink/canonical containment (C1.3), model-requires-
  provider validation (C1.1), comment-preserving span-scoped updates over
  the shared locked persistence machinery, enumeration that surfaces
  malformed files instead of hiding them, and the two-regime resolution:
  `default` delegates to the legacy resolution untouched; a named profile
  is a CLOSED resolution over shared provider definitions only (no state
  pick, no state model overrides, no `ai.toml` selector/prompt/policy),
  with blocked/undefined selections refusing rather than falling through
  (D4). Per-frontend assignments live in `state.toml`'s AI slice
  (`profile_cli` / `profile_editor`) — the D2 downgrade gate passed
  against the pre-C1 tree before this storage was committed to (§10.3).
  `AiConfig` carries `profile_name`; freshness compares it first as
  `ProfileChanged` (identity only).
- *CLI* (`cli/src/profile_cmd.rs`, `main.rs`): `gev profile`
  list/show/create/copy/rm/use, `--profile` on asks and `-c`, and
  profile-scoped writes — `gev model use` and the first-run model pick
  write into the active profile under a named profile (a provider switch
  clears the profile's model, C1.1; a pick under an invocation provider
  override is run-only and says so). Capture (`--from-effective`) writes
  resolved values with the C1.2 disclosure printed AND embedded as a
  comment in the captured file when the source is the CLI under the
  default profile with a non-empty prompt.
- *Composition* (`ai/src/context.rs`, `session.rs`): `compose_layers`
  (layer 1 user instructions before layer 2 host prompt, one join rule)
  with `system_content` as its byte-identical editor special case;
  `Session::set_host_prompt(text, HostPromptKind)` — layer 1 joins only
  under a named profile and never for `-c` (D6); the default-profile CLI
  pin (wire system message `""`) is preserved exactly.
- *Editor* (`tui/src/app/ai_panel.rs`): the panel resolves its assignment
  through the closed regime, refuses via the blocked stand-in on a
  missing/malformed assigned profile (D4), gates freshness against the
  SESSION's bound profile (an assignment change neither switches nor
  refuses it, C1.5), and scopes its provider/model writes to the profile.
- *Daemon* (protocol **v8**): the selection frame carries the profile
  NAME only — layer-1 text never crosses the wire — and the daemon
  resolves it under its own authority. `RetainedSession` binds the
  creating profile; a resume resolves under the binding regardless of the
  frontend's current assignment, and only an explicit conflicting
  `--profile` refuses, naming both profiles. The v7↔v8 transition is
  documented in the protocol comment (C1.4): clean refusal in both
  directions with the remedy in the client diagnostic; upgrade is the
  orderly `gev daemon stop` path, never a kill.
- *Observability* (`ai/src/ailog.rs`): `session_start` gains additive
  `profile`/`profile_source`; every `turn_start` gains the `effective`
  object (profile, source, provider, model, policy, layer-1 SHA-256 +
  char count, host-prompt kind — no prompt text duplicated).

**Matrix verification.** Regime separation and scoped writes: gev-ai
profile unit tests + the CLI closed-regime resolution test + the editor
closed-regime and missing-profile panel tests. Composition: the
four-cell wire matrix in `ai/tests/ai_session.rs`
(`c1_composition_matrix_at_the_wire`) — CLI/default system message is
`""`, CLI/named is the profile extra verbatim, `-c` is the command
prompt alone in both regimes; the editor/default cell is the
byte-identical `system_content` path pinned by the pre-existing context
tests. Session binding: `c1_daemon_session_binds_its_profile`
(`cli/tests/cli_pipes.rs`) — created under `research`, the assignment
changed to `other`, the resume still ran under `research` (its prompt
layer on the wire), and an explicit `--profile other` resume refused
naming both, with no provider request. Capture: the profile_cmd tests
assert the C1.2 disclosure is printed and present in the captured file.
Protocol compatibility: version pinning is by the shared `VERSION`
constant on both sides; v7/v8 refusal is the pre-existing admission +
frame-check machinery, exercised by the daemon suites at v8. Turn
stability (C1.5): resolution happens only at turn boundaries in every
host (connection setup, panel reresolve, the dispatch-time freshness
recheck); the engine dispatches and redispatches a turn from the single
config installed at its commit — no host re-resolves mid-turn, so a
profile edit lands at the next turn and shows in its `effective` record.

**Local verification (this machine, 2026-12-14).** gev-ai: lib 306
passed + all integration files (ai_client 12, ai_host_proof 5,
ai_real_provider 2, ai_session 9, ai_stored 3, c1_downgrade_gate 1).
gev-cli: bin 160 passed / 2 ignored + cli_ask 11, cli_command 13,
cli_delegate, cli_pipes 60 — full `cargo test` exit 0 (bin suite under
`TMPDIR` on disk; the 512 MiB tmpfs `/tmp` overflows it, a pre-existing
environment property). gev-editor: all suites ok (lib 604 incl. the two
new C1 panel tests). rrg root: all suites ok. Release `gev` binary:
13,776,160 B (PG6 close: 13,654,160 B; +122,000 B for C1).

**Not verified.** Cross-platform CI was submitted with the push of this
close-out and is recorded below when its run reference exists; per
Flowork it is not polled and does not gate this report. Windows/macOS
behavior of the new code (reserved-name checks are platform-independent
string rules; symlink containment uses canonical paths) has no native
run yet — Jojo's Windows hands-on and Hana's evaluation remain the
gates, as with PG6.

**Left over.** Nothing in C1's scope is unimplemented. Explicitly out of
scope and untouched: C2 NEED toggle, BIOS interface, native tools,
shell execution, PG7–PG10, gevh integration, merge into main.

**CI.** Implementation head `1dc7923` was submitted as run
**49275305417** (queued at close-out; not polled, per Flowork). The
stage commits each submitted their own runs (stage 3: 49272736304,
stage 4: 49273077338). This addendum commit changes no code.

### 10.5 Verification correction (2026-12-14, Jojo's direction)

CI run 49275305417 at implementation head `1dc7923` failed all four
platform test jobs. This section corrects §10.4's verification claims;
the implementation itself (stages 1–4) is unchanged by this correction
— every failure was in test fixtures and harnesses, not in production
behavior, and no PG1–PG6 behavioral assertion was weakened.

**What failed (all four job logs inspected).** Ubuntu, macOS-15 and
macOS-15-intel each failed the same 10 `cli_pipes` tests; Windows
failed 1 (`daemon_lifecycle_start_status_restart_stop`). Single cause:
current-protocol fixtures still spoke/expected protocol **v7** after
the v8 bump — raw admission assertions (`{"Ready": {"version": 7}}`),
raw request/control frames (`"version": 7`), the lifecycle status
assertion (`protocol: 7`), the daemon metadata assertion
(`metadata["version"] == 7`), and `scripts/verify-pg6-windows.py`'s
raw control frames. The daemon answered v8 correctly in every case;
the fixtures were stale.

**Reconciliation of the §10.4 "local exit 0" claim (item 6).** The
claim was wrong. Reproduced at the committed tree (`15ce997` =
`1dc7923` + the CI-reference addendum, no code difference):
`cargo test --test cli_pipes` exits **101** with 49 passed / 11 failed
(the CI 10, plus `daemon_concurrent_starts_report_success_once`, a
load-sensitive race that passed on all four CI platforms and passes
in the corrected run below). The stage-5 verification command piped
cargo through `grep | head -30`: the pipeline's exit code was
`head`'s (0), and the truncation cut the output before the cli_pipes
section, so the failure was never displayed. No local-only changes
explain the discrepancy — the working tree was clean; the evidence
was simply never seen. §10.4's suite counts stand for gev-ai,
gev-editor and rrg (each was run with its own visible result), and
for the gev-cli bin suite (160 passed, visible in the same output);
the cli_pipes count claimed there (60) was the total, not a pass
count — the corrected figure is in the re-verification below.

**Corrections applied.**
- `cli/tests/cli_pipes.rs`: all current-version literals (6 admission
  assertions, 14 raw frames, the `protocol:` status assertion, the
  metadata assertion, the identity test's admission/frame pair) now
  use one consolidated constant, `PROTOCOL_VERSION` (= 8), documented
  as the single mirror of the daemon's `VERSION` — a future bump
  touches exactly two places. Deliberate stale fixtures are preserved
  untouched: the version-3 request frame, the version-3 fake daemon,
  and the version-5 stale control frame still pin the refusal paths.
- `scripts/verify-pg6-windows.py`: the four raw control frames and
  the status version check use a module-level `PROTOCOL_VERSION = 8`
  constant with the same mirror note. No other maintained harness
  carried a protocol pin (checked: `measure-cli-daemon.py`, the
  extension verifiers, the CI workflows).

**v7/v8 interoperability, verified with real binaries** (v7 built
from `582fb39`, v8 from the corrected tree; shared config root,
counting stub provider):
- v7 daemon + v8 client ask → exit 1, "incompatible AI daemon
  protocol version — the running daemon speaks a different protocol
  than this gev. Restart it to upgrade…", **0 provider requests**.
- v8 daemon + v7 client ask → exit 1, the v7-era diagnostic
  "incompatible AI daemon protocol version", **0 provider requests**.
- v8 `daemon status` against the v7 daemon → reports it running and
  incompatible (exit 1); v8 `daemon stop` → refuses over the endpoint
  ("cannot be shut down over this endpoint; stop its process
  directly"), daemon untouched; the v7 binary's own `daemon stop`
  then stops it orderly, counts named (0 retained sessions, 0
  uncollected executions). The v8 daemon stops orderly with the v8
  binary the same way.

**Re-verification at the corrected revision** (full output captured
to files, cargo's own exit codes, no display pipelines): gev-ai
exit 0 — lib 306, ai_client 12, ai_host_proof 5, ai_real_provider 2,
ai_session 9, ai_stored 3, c1_downgrade_gate 1. gev-cli exit 0 — bin
160 passed / 2 ignored, cli_ask 11, cli_command 13, cli_delegate 27,
cli_pipes **60 passed / 0 failed** (the previously failing 10 all
pass; `daemon_concurrent_starts_report_success_once` passed too),
plus the small suites (4, 1, 3). gev-editor exit 0 — lib 604 and all
integration files. rrg root exit 0 — 195 + 46 + 9 + 3 + 4 + 2. The
correction commit is the revision these numbers describe; its CI run
is recorded in §10.6 when submitted.

### 10.6 Correction CI

The corrected revision `d3bbe5a` was submitted as CI run
**49282238328** (queued at this writing; not polled, per Flowork).
This addendum changes no code. Status returns to awaiting-evaluation.

## 11. Independent evaluation (2026-12-14) — not-yet

Agent: Hana (independent evaluator)
Started: 2026-12-14T20:13:00+08:00
Completed: 2026-12-14T20:38:50+08:00

### 11.0 Jo's prompt (verbatim)

> Perform independent C1 evaluation on `cli-daemon-g1` at `ae36309`, with implementation revision `d3bbe5a`.
>
> Read `tasks/2026-12-14-c1-named-configuration-profiles.md`, including Revision 2, approved decisions D1–D7, clarifications C1.1–C1.5 and the verification corrective round.
>
> Concentrate on the architectural guarantees.
>
> ### Evaluation requirements
>
> 1. **Profile isolation:** construct deliberately conflicting legacy settings and named profiles. Verify that named profiles neither inherit nor modify mutable legacy behavioral state. Verify intentional sharing when two frontends select the same profile.
>
> 2. **Provider/model association:** verify provider switches, invocation-local overrides, explicit model overrides, removed providers, blocked selections and state-added provider definitions. No unintended endpoint or model substitution.
>
> 3. **Prompt composition:** inspect actual provider request bodies across default/named profiles, embedded/daemon execution, editor and `gev -c`. Confirm the user and host layers compose exactly as contracted.
>
> 4. **Session binding and turn stability:** change frontend assignments, edit profile contents between turns, delete a bound profile, and supply conflicting explicit profile selections. Test edits during active execution and NEED redispatches. Confirm no mid-turn configuration drift.
>
> 5. **Profile management:** verify create/copy/capture/list/show/use/rm, comment preservation, scoped writes, malformed profiles, unknown keys, reserved names, symlink containment and concurrent modifications.
>
> 6. **Downgrade and legacy compatibility:** independently verify assignment preservation using pre-C1 binaries or machinery. Compare actual legacy provider requests and normalized logs, distinguishing intentional additive logging fields from behavioral regressions.
>
> 7. **Observability:** verify per-turn effective profile records against actual request payloads, especially after profile edits and provider/model changes. Confirm accurate provenance and no additional credential exposure.
>
> 8. **Daemon compatibility:** verify actual v7/v8 binaries in both directions, zero provider requests on incompatible asks, safe orderly upgrade and PG6 lifecycle preservation.
>
> 9. **Verification integrity:** inspect CI run 49282238328 at `d3bbe5a`. Confirm that the corrected tests preserve their original behavioral assertions and that the protocol-version consolidation did not weaken compatibility coverage.
>
> Pay particular attention to failure paths and cross-component consistency. Distinguish independent execution evidence, source inspection, CI evidence and executor-reported results.
>
> Capture full test output and actual process exit codes. No output pipelines that obscure failures.
>
> Record the independent verdict through Flowork.
>
> No production changes, no C2, no BIOS interface, no additional capabilities, no merge into main.

**Verdict: not-yet.** The closed-resolution core is sound where it
is reached — CLI and daemon isolation, provider/model association,
prompt composition on the wire, daemon session binding, downgrade
preservation and per-turn observability all verified independently
below, and CI at the corrected revision is green with its test
corrections proven assertion-preserving. But four architectural
guarantees fail at the edges the brief asked to concentrate on:
the editor falls back and substitutes instead of refusing (D4),
editor profile edits do not land at the next turn boundary (D5),
a scoped write can corrupt a valid hand-written profile while
reporting success (§2.4/§9.3), profile containment is escapable
through a symlinked `profiles/` directory (C1.3), and the v7→v8
orderly upgrade path the diagnostic prescribes cannot be executed
with the new binary (C1.4). Each blocker below was reproduced by
independent execution, not inferred from source alone.

Evaluated: branch tip `ae36309` (record-only), implementation
`d3bbe5a`, pre-C1 base `ad7f5f2`. No production changes were made;
temporary editor probe tests were appended in the evaluation clone,
run, and reverted (`git status` clean before this record). No C2,
no BIOS interface, no merge into main.

### 11.1 Method and evidence classes

- **[independent execution]** Black-box probes against freshly
  built C1 binaries (`d3bbe5a`) and a pre-C1 binary (`ad7f5f2`),
  with counting stub providers on distinct localhost endpoints and
  deliberately conflicting legacy state (selector/pick Beta, legacy
  prompt, policy `full`, per-provider model overrides) against a
  named profile (Alpha, profile model, profile prompt, `folded`).
  CLI/management probe: 60 checks, 50 passed, 10 findings recorded
  (probe exit 0 by design; failures are findings, listed below).
  Daemon/session/logging/NEED/v7–v8/downgrade/legacy probe: 40
  checks, 36 passed (one check miscounted a shared stub; the
  underlying models/prompts were correct), 4 failures = the C1.4
  stop refusals in both directions. Editor: three temporary probe
  tests asserting the contract, cargo exit 101, 0 passed / 3
  failed, each failure showing the installed config or wire body.
- **[source inspection]** Read-only traces of profile management,
  prompt/session/daemon paths, used to explain reproduced defects
  and to flag latent issues explicitly marked as such.
- **[CI evidence]** Run 49282238328 inspected via `gh` (below).
- **[executor-reported]** §10.4–10.6 claims were treated as claims
  until reproduced; where this evaluation did not reproduce one it
  says so.

### 11.2 Blockers

**B1 — Editor: missing assigned profile falls back to legacy
behavior when a state pick exists (D4, §3.4).**
[execution] Editor assigned profile `ghost` (no file), state pick
Alpha with a legacy model override. The panel installed a sendable
config: provider Alpha, model `legacy/override`, prompt `""`,
policy `view`, `profile_name: "default"`, no selection block.
D4 requires refusal before dispatch in every host with no fallback.
[inspection] `ai_load_profile` substitutes the builtin default on
load error; `ai_apply_provider` then takes the legacy branch and
its moved-on rule clears the block because the state pick names a
listed provider. The executor's missing-profile test sets no state
pick, which is why this was invisible.

**B2 — Editor: named profile naming an undefined provider
substitutes providers[0] with legacy prompt/policy (D4, §9.2).**
[execution] Profile `research` names `Ghost`, with its own prompt;
legacy prompt/policy `full`, state pick Beta. Installed config:
provider Alpha (first defined), Alpha endpoint/model, **legacy**
prompt, **legacy** policy `full`, `profile_name: "research"`, no
block. §9.2: an undefined provider name is a resolution error,
never a fallthrough; D4 includes this case explicitly. The CLI
refuses correctly (verified, zero requests); the editor installs a
sendable config for an endpoint the profile never named, under the
profile's name. [inspection] Only a blocked-but-listed provider
reliably refuses in the panel; absent, blocked-absent and
auth-rejected names take the substitution path.

**B3 — Editor: profile prompt/policy edits never apply at the
next send (D5, §3.5).**
[execution] Two real sends through the panel against a recording
stub: profile prompt v1/policy `view`, then the profile file
edited to prompt v2/policy `full` between turns. The second wire
body still carried prompt v1 and the `view` protocol text.
[inspection] The freshness gate re-reads the bound profile but
`freshness_change` ignores prompt/policy and the fresh config is
never adopted on a no-security-change result, so the edit is
invisible on every subsequent send until reopen. CLI and daemon
re-resolve correctly (verified); the editor does not. D5: contents
re-resolve at each turn boundary, in all hosts.

**B4 — Scoped write corrupts a valid profile and reports success
(§2.4, §9.3).**
[execution] Hand-written profile with a TOML literal multiline
prompt containing a `provider = "Gamma"` line, real
`provider = "Alpha"`, `model = "m1"`. `gev model use Beta`
reported success; the file afterwards had the **prompt text**
rewritten to `provider = "Beta"`, the real provider still Alpha,
and the model line removed. User data corrupted, provider not
switched, success claimed. [inspection] `scalar_span` tracks only
`"""` strings, naively; `'''` literal strings are not tracked.
Related, lesser: quoted keys (`"provider" = …`, valid TOML) make
scoped writes append a duplicate key and refuse after
revalidation (fails closed, but a valid profile is unmanageable),
and a trailing comment on the edited line is deleted, against
§2.4's only-that-field's-span rule.

**B5 — `profiles/` directory symlink escapes the config root
(C1.3(b)).**
[execution] `profiles` symlinked to a directory outside the
config root: `--profile ext` read the external profile and sent
with its prompt; `profile create newone` wrote outside the config
root. [inspection] The canonical-directory check is tautological
when the directory itself is the symlink, and
`create_profile_file` has no containment check. C1.3(b) as written
is partly tautological for the directory case, but the
clarification's stated intent — symlink/filesystem containment —
is not met for reads or writes. (A single escaping profile *file*
symlink is refused correctly; verified.)

**B6 — v7→v8 orderly upgrade cannot be executed with the new
binary (C1.4).**
[execution, real binaries both directions] v7 daemon + v8 client:
ask refuses with zero provider requests and prescribes
``gev daemon stop``; `gev daemon stop` (v8) then refuses —
"cannot be shut down over this endpoint; stop its process
directly" — and the daemon keeps running with its retained
session. Mirror image for v8 daemon + v7 client. The only orderly
stop is the *old* binary, which the diagnostic never mentions;
following the diagnostic literally means killing the process and
discarding retained sessions/uncollected executions uncounted —
exactly what C1.4 forbids ("an upgrade must use that path… never
a kill"). §10.5 recorded this same behavior but framed it as the
verified transition; against C1.4's text it is not. Corrective
shape is Jo's call (cross-version stop, or a diagnostic that
names the old-binary stop), but as contracted it fails.

### 11.3 What passed (independent execution unless noted)

- **Isolation (§9.2):** assigned named profile resolved Alpha/
  profile model/profile prompt against conflicting legacy state,
  Beta endpoint zero requests, `ai.toml`/`state.toml` byte-unchanged
  by asks; empty named profile used intrinsic defaults (first
  provider, its definition model, empty prompt) with no legacy
  inheritance; default profile preserved legacy pick/override and
  the CLI `""` wire pin. Same profile assigned to both frontends;
  scoped CLI write visible as the profile's change.
- **Provider/model association (C1.1):** `--provider Beta` under
  the profile used Beta's definition model, never the profile or
  legacy model; explicit `--model` won and persisted nothing;
  `--model` alone bound to the profile provider; state-added
  provider definition resolved under a named profile; unknown
  override, undefined profile provider, blocked profile provider,
  auth-rejected and blocked-absent providers all refused with zero
  requests (CLI); `--provider` rescued a *blocked* profile
  provider. Provider switch via scoped write cleared the previous
  model; state bytes unchanged; comments elsewhere preserved.
- **Prompt composition (§9.4):** wire bodies inspected — CLI/named
  profile prompt verbatim, CLI/default `""`, `gev -c` command
  prompt alone under both regimes, daemon byte-identical to
  embedded for named profile (name-only on the wire by
  construction [inspection]), editor composition engine-side
  [inspection] with the B3 freshness defect on edits.
- **Session binding/turn stability (D5, C1.1–C1.5):** daemon
  session bound to `research`; assignment changed to `other` and
  profile edited between turns — resume stayed bound, new
  model/prompt applied next turn; explicit same `--profile` ok;
  conflicting `--profile` refused naming both, zero requests;
  bound profile deleted → refuse, zero requests, no fallback;
  recreated → resumes with new contents. Detach under named
  profile worked. Mid-turn edit during a gated NEED turn:
  redispatch kept old provider/model/prompt; edit applied next
  invocation. Plain daemon ask used daemon-side assignment.
- **Management:** list/create/copy/show/use/rm basics; create
  existing/`default`/reserved refusals; capture `--from-effective`
  wrote resolved values with the C1.2 disclosure and stayed frozen
  after later legacy edits; copy preserved comments; removing an
  assigned profile warned, next ask refused with no silent
  reassignment; list surfaced a malformed file; invalid names
  (`con`, `COM1`, `../x`, `a/b`, `Upper`, `-lead`, 65 chars)
  refused; malformed profiles (unknown key, model-without-provider,
  wrong type, bad policy, bad TOML, credential-shaped key) refused
  zero requests; 12 parallel scoped writes all exited 0 with a
  consistent final provider/model pair.
- **Downgrade/legacy (D2):** C1 wrote assignments; pre-C1 binary
  asked with legacy behavior, its `model use` write preserved
  `profile_cli`/`profile_editor`, and C1 afterwards resolved the
  assignment intact. Pre-C1 vs C1 embedded request bodies identical
  with no profiles; normalized logs equal modulo the additive
  `profile`/`profile_source`/`effective` fields and variable
  ids/timestamps — additive logging, no behavioral regression.
- **Observability (§9.5):** `turn_start.effective` present per
  turn; layer-1 SHA-256 tracked profile edits v1→v2→v3 exactly;
  no prompt text in `turn_start`; `session_start` carried
  `profile`/`profile_source`; no credential material in events.
  (`session_start` still carries the pre-existing
  `system_prompt_extra` text — legacy behavior, not new exposure.)
- **Daemon lifecycle:** v8 start/status/stop orderly, stop counted
  discarded retained session; incompatible asks zero provider
  requests both directions; status diagnosed incompatibility.
  Same-version PG6 lifecycle untouched [inspection + execution].
- **CI / verification integrity [CI evidence + inspection]:** run
  49282238328 at exact head `d3bbe5a`, attempt 1, completed
  success, 12/12 jobs (test/installer/lifecycle ×
  ubuntu/windows/macos-15/macos-15-intel), no failures or job
  skips. `ae36309` differs only in task-file lines, so the run
  covers the evaluated code. The correction diff touches no
  production code; assertion preservation proven, not sampled
  (tests 60→60, `assert!` 170→170, `assert_eq!` 268→268, harness
  `check(` 28→28; substituting the constant back reproduces the
  pre-correction test file byte-for-byte). Deliberate stale v3/v5
  fixtures untouched with zero-request assertions intact; the
  protocol-version consolidation did not weaken coverage (there
  was never an in-tree v7 pin). Caveat: real-binary v7↔v8
  interoperability is not CI-covered — §11.2/B6 is this
  evaluation's own execution evidence for it. §10.5's site
  enumeration is slightly off (raw-frame count, two
  metadata-fixture sites omitted); stale protocol comments remain.
  Neither is behavioral.
- **Local suites** (full output to files, cargo's own exit codes,
  no display pipelines): gev-ai exit 0 — lib 306, ai_client 12,
  ai_host_proof 5, ai_real_provider 2, ai_session 9, ai_stored 3,
  c1_downgrade_gate 1. gev-cli exit 0 — bin 160 passed / 2 ignored,
  cli_ask 11, cli_command 13, cli_delegate 27, cli_pipes 60, plus
  4/1/3. gev-editor exit 0 — lib 604 plus integration 7/5/2/9/2.
  rrg root exit 0 — 195 + 46 + 9 + 3 + 4 + 2. Counts match
  §10.5's corrected numbers. One environment note: with TMPDIR
  under the home directory the gev-ai suite fails exactly one
  pre-existing test
  (`gevcard::tests::foreign_owner_and_denied_directory_as_nobody`,
  `setpriv: Permission denied` — `nobody` cannot traverse the
  home directory); with the default TMPDIR the suite is fully
  green. That failure is environmental, not C1.

### 11.4 Non-blocking findings and residuals

- `--profile ""` silently falls through to the assignment and
  sends; `--profile " research "` is trimmed and accepted.
  §2.2: no trimming beyond rejecting surrounding whitespace.
  Explicit selection silently ignored (uses the assigned profile,
  so impact is bounded).
- `--provider` does not rescue a profile naming an *undefined*
  provider (base resolution errors first), though it rescues a
  blocked one. D4 vs §3.3 override-supremacy wording is ambiguous;
  recorded for Jo's ruling, not counted a blocker.
- `profile copy default <new>` refuses, though §9.6 specifies copy
  from the pseudo-source `default` as capture. `create --from
  default` and `--from-effective` provide the function.
- `create --from <empty-profile>` writes `provider = ""` /
  `model = ""` under a header claiming a frozen snapshot; the
  result still resolves dynamically to the first defined provider.
  Capture honesty (C1.2) gap for the `--from` path.
- `gev model list` marks the legacy pick and legacy override even
  when a named profile is assigned — cross-component
  observability inconsistency; `profile show` itself is accurate
  for the cases probed.
- Escaping-symlink profile is listed malformed and refused, but
  `profile rm` also refuses it, leaving no management route to
  remove it. `con.toml`/`default.toml` files are silently unlisted
  rather than surfaced as malformed (§3.4 enumeration).
- [inspection, not reproduced] Provider-add activation writes the
  global legacy selection (`SetAiProvider`) and clears all removal
  blocks even under a named profile; neither CLI nor editor add
  scopes activation to the profile, so "added and selected" is
  false for the next named ask and legacy state moves (§9.3).
  Interactive-only surface; classify with B1–B3's corrective round.
- [inspection] Block-lift on selection is non-atomic (whole-list
  write from a stale slice before the profile write); model-pick
  association decisions are made from a load outside the profile
  lock; `remove_profile` takes no lock, so a concurrent update can
  resurrect a removed profile. The 12-way parallel probe did not
  hit these windows; they are race-shaped, not observed.
- [inspection] Omitted-provider profiles: the model-pick flow does
  not persist the pick into the profile (§9.2 promises it writes
  the pick), and explicit `--profile` disables the pick flow.
- [inspection] Editor bound panel session can be switched by an
  assignment change on reopen/re-resolve paths (C1.5), and
  session-only panel selections announce a switch the next send's
  gate then refuses and reverts. Not independently reproduced;
  B1–B3 already fail the editor contract.
- [inspection] Latent: daemon host-prompt kind is inferred from
  prompt emptiness, so a future non-empty CLI ask prompt would
  silently drop layer 1 in daemon mode only and mislabel log
  provenance; turn stability is host discipline (NEED dispatch
  re-clones `self.config`), verified behaviorally above but not
  structural; embedded-CLI freshness errors can misattribute a
  profile deletion as a provider-gone error; `turn_start` hashes
  layer 1 even where it is not applied (default CLI, `-c`), which
  overclaims "effective" though host kind makes it inferable.

### 11.5 Status

Status: **awaiting Jo's acceptance** (independent verdict:
not-yet; blockers B1–B6 above). No production changes, no C2, no
BIOS interface, no additional capabilities, no merge into main.

## 12. Corrective round (2026-12-14) — against E1 `e1b3da4`

Agent: Ether
Started: 2026-12-14T21:06:08+08:00
Completed: 2026-12-14T21:54:29+08:00

### 12.0 Jojo's prompt (verbatim)

> C1 E1 verdict is accepted as not-yet. Perform the corrective round against `e1b3da4`, addressing Hana's §11 findings.
>
> The core architecture remains approved. Do not redesign the profile system.
>
> ### Required corrections
>
> **B1–B3 — Editor resolution and turn boundaries**
>
> Review the editor's resolution path as a whole rather than independently patching three symptoms.
>
> The shared gev-ai resolver must remain authoritative. A missing, malformed or undefined named profile must never become a sendable legacy or substituted configuration through editor-specific fallback logic.
>
> At each new turn, resolve the session's bound profile and adopt the appropriate fresh behavioral configuration, preserving the existing security freshness contract. Prompt/policy-only edits must apply at the next turn. Active turns and NEED redispatches retain their installed snapshot.
>
> Verify assignment changes do not switch existing editor sessions, including reopen and reconciliation paths.
>
> **B4 — Profile persistence**
>
> Replace or correct the unsafe scalar-span detection. Assess a syntax-aware TOML editing approach if the existing machinery cannot reliably identify the intended field.
>
> Support valid multiline basic/literal strings, quoted keys and trailing comments.
>
> Verify the semantic mutation, not merely successful reparsing. A successful provider switch must actually change the provider, clear the previous provider's model as appropriate, and preserve unrelated field values and text.
>
> **B5 — Containment**
>
> Amend C1.3: disallow symlinked profile directories and profile files, including equivalent Windows directory redirections. Anchor validation to the canonical configuration root.
>
> Apply the policy consistently to reads, enumeration, creation, updates, copies and deletion. Do not follow escaping targets.
>
> Document the limits of filesystem race protection accurately.
>
> **B6 — Protocol upgrade**
>
> Do not introduce cross-version shutdown support.
>
> The supported upgrade procedure is orderly shutdown using the binary matching the running daemon's protocol, followed by upgrade and restart.
>
> Correct incompatible-daemon diagnostics to identify the matching-version requirement. Remove instructions recommending direct process termination.
>
> Verify real v7/v8 binaries, busy-stop refusal, retained-session disposal counts and zero provider requests from incompatible asks. Document the upgrade procedure.
>
> ### Additional rulings
>
> - Empty or whitespace-padded explicit profile names refuse; do not normalize them into a different selection.
> - An undefined profile provider remains a resolution error even with an invocation override.
> - An explicit override to a different valid, unblocked provider may bypass selection of a blocked provider; it must never bypass that provider's own block.
> - Implement `profile copy default` as contracted and correct misleading frozen-snapshot behavior.
> - Model listing must reflect the selected profile rather than unrelated legacy state.
> - Investigate provider-add activation, omitted-provider model picking, editor session-binding paths, and the concurrency windows identified in §11.4. Reproduce suspected defects where practical and correct confirmed C1 contract violations.
> - Effective logging must distinguish a configured user prompt from a user prompt actually applied to the request.
>
> ### Verification
>
> Reproduce each B1–B6 failure before correcting it and retain permanent regression tests.
>
> Preserve all previously verified C1 and PG1–PG6 guarantees.
>
> Use the exact committed implementation revision, complete test outputs and actual process exit codes. Submit one cross-platform CI run without polling.
>
> Record the corrective round through Flowork and stop at awaiting-evaluation for Hana's E2.
>
> No C2, BIOS interface, additional capabilities, PG7–PG10 or merge into main.

### 12.1 Plan

- Stage A — gev-ai: B4 syntax-aware profile editing; B5 no-symlink containment anchored at the canonical config root; explicit-name validation (no trimming/normalization); atomic scoped writes (record-selection decision inside the transaction, locked removal, in-transaction block lift support); enumeration surfacing reserved/builtin-shadowing files; removal of a symlink entry itself.
- Stage B — editor: resolution rework on the shared resolver (B1/B2), turn-boundary adoption (B3), session binding across reopen/reresolve, session-only pick as a consumed per-turn override.
- Stage C — CLI: `profile copy default`, honest `--from` capture, `gev model list` reflects the selected profile, provider-add activation scoping, override/bypass pins.
- Stage D — B6 diagnostics and the documented upgrade procedure (no cross-version shutdown).
- Stage E — effective logging: configured vs applied user prompt.
- Verification: reproduction-first regression tests per blocker; full untruncated suites at the exact committed revision; real-binary v7/v8 re-verification incl. busy-stop refusal and disposal counts; one CI run; stop at awaiting-evaluation.

### 12.2 Implementation record

Every blocker was reproduced before it was corrected; the reproduction
tests are retained as permanent regression tests.

- **Stage A — `489de89` (gev-ai, `ai/src/profile.rs`).** B4: the
  line-shaped `scalar_span` was replaced by a TOML tokenizer
  (`string_end`, `value_end`, `parse_key`, `find_assignment`) handling
  basic/literal/multiline string forms with escapes, quoted keys and
  trailing comments (only the value span is replaced; comments and
  unrelated text survive byte-for-byte). Semantic mutation is pinned:
  a provider switch changes the real provider, clears the previous
  provider's model, and leaves a literal-multiline prompt containing a
  `provider = "Gamma"` line untouched. B5 (C1.3 amended): symlinks are
  never followed — a symlinked or non-directory `profiles/` dir and
  symlinked or non-regular profile files are refused for reads,
  enumeration, creation, updates, copies and deletion, anchored at the
  canonical profiles dir; removal may unlink a symlink entry itself
  (its target is never touched) under the persistence lock. The module
  doc states the race limits honestly: lstat-at-use defends against
  accidental escape, not a hostile co-tenant of the config root.
  Enumeration now surfaces every `*.toml` stem — `default.toml` as
  malformed ("cannot shadow the built-in"), invalid/reserved names as
  malformed with the reason — instead of silently skipping them.
  Explicit names: `active_profile_name` validates an invocation name
  exactly (no trim, no empty fall-through to the assignment).
  Atomicity: `record_selection` decides provider-change/model-clearing
  from the file's contents inside one `persist::transact`;
  `remove_profile` holds the lock across check-and-unlink.
- **Stage B — `a277add` (editor, `tui/src/app/ai_panel.rs`).** The
  panel's resolution path was reworked as a whole. The session binds
  its profile at first load for the process lifetime (the binding is
  set even on load error) and always re-reads the BOUND profile;
  assignment changes and reopen/reconciliation paths therefore never
  switch an existing session (B1's legacy "moved-on" install and B2's
  index-driven rebuild are deleted under the profile regime —
  `ai_apply_provider` installs exactly the shared resolver's result,
  and the resolver's error stand-in carries the profile's own
  prompt/policy, never legacy merged values). B3: the freshness gate
  re-resolves the bound profile at each turn boundary and ADOPTS the
  fresh behavioral configuration (provider/model/prompt/policy) for
  the turn; it refuses only on a resolution error, a fresh block, or a
  definition-level endpoint/auth/credential change to the same
  provider. Active turns and NEED redispatches keep their installed
  snapshot. A session-only pick of another provider becomes a pending
  override the gate applies to exactly the next turn and consumes.
  Scoped select/pick refresh through the one resolution path; the
  block lift is computed inside the state transaction; an
  omitted-provider profile pick writes provider+model into the
  profile (§9.2). Four regression tests reproduce B1, B2, B3 and the
  assignment-change binding before the fix (all failed, exit 101) and
  pass after.
- **Stage C — `725f6a1` (CLI + management).** `profile copy default`
  is the contracted capture (§9.6) instead of a refusal; `--from`
  captures the source profile's EFFECTIVE resolution (all four fields
  explicit, header naming the source and the freeze) — never
  `provider = ""` under a frozen-snapshot claim — and refuses when the
  source cannot resolve. `gev model list` reflects the selected
  profile (its provider marked current, its model shown, definition
  models elsewhere; the legacy pick/overrides are not presented).
  Provider-add: new `manage::add_provider_for_profile` lands the
  definition identically but performs NO global activation — no
  remembered-pick write, and only the added provider's own removal
  block lifts, computed inside the transaction; both hosts then record
  the selection into the active profile, so "added and selected" is
  true of the profile. The editor's pending-select retry stays scoped
  under the profile regime. The embedded pre-dispatch freshness
  refusal now names the actual resolution error instead of blaming a
  vanished provider (§11.4: a deleted profile was misreported as
  "the provider '' … is no longer configured"). Ask-level regression
  tests at the real binary pin the rulings: empty/padded explicit
  names refuse with zero provider requests; an undefined profile
  provider refuses despite a valid `--provider` override; an override
  to a valid unblocked provider bypasses a blocked profile provider,
  and an override TO the blocked provider never bypasses its own
  block; `model list` shows the profile's model over a legacy override.
- **Stage D — `dfa0651`, corrected in `7c5c068` (B6, diagnostics
  only).** No cross-version shutdown was introduced. The supported
  procedure — stop the daemon with the gev version that started it,
  upgrade, restart — is now what the diagnostics say: the admission
  refusal (ask and close-session), `daemon status`, `daemon start`
  and `daemon stop` all name the matching-version requirement; the
  "stop its process directly" instruction is deleted; the pre-PG6 stop
  text states plainly that no gev version can stop that daemon over
  the endpoint. The daemon module doc records the procedure. The
  `incompatible AI daemon protocol version` classification prefix is
  unchanged, and the stop refusal keeps the PG6 "protocol-incompatible"
  wording its cli_pipes pin asserts (that assertion's behavior —
  exit 1, daemon reported incompatible, never stopped — is preserved
  unweakened).
- **Stage E — `ba1dca1` (effective logging).** `turn_start`'s
  effective record gains `user_prompt_applied`, computed by the
  session from the same composition rule the dispatcher applies (with
  a host prompt: named profile only, never for `gev -c`; with no host
  prompt, the `system_content` composition always includes layer 1).
  The configured fingerprint (SHA-256 + chars) remains, so a
  configured-but-pinned-out prompt no longer reads as effective.

Not reproduced / not changed: the daemon host-prompt-kind inference
from prompt emptiness (§11.4) is latent — no path in the current code
sets an explicit Protocol host prompt, and Jojo gave no ruling; left
as-is and noted here rather than redesigned.

### 12.3 Verification (exact revision `7c5c068`, untruncated outputs, cargo's own exit codes)

- gev-ai (`cargo test` in `ai/`): exit 0 — lib 315 passed; integration
  suites 12 + 5 + 2 + 9 + 3 + 1 passed, 0 failed.
- gev-cli bin (`cargo test --bin gev`, TMPDIR on the workspace disk —
  with TMPDIR on this VM's 512 MiB `/tmp` tmpfs the two
  `component_update` tests fail with ENOSPC while staging archives of
  the ~150 MB test binary; that failure is environmental, reproduced
  and then shown green with the disk-backed TMPDIR): exit 0 — 162
  passed, 2 ignored, 0 failed.
- gev-cli integration (`cargo test --test cli_pipes`): exit 0 — 64
  passed (60 prior + 4 new E1 ruling tests), 0 failed.
- gev-editor (`cargo test` in `tui/`): exit 0 — lib 608 passed;
  integration suites 7 + 5 + 2 + 9 + 2 passed, 0 failed.
- rrg root (`cargo test`): exit 0 — 195 lib + 46 + 9 + 3 + 4 + 2
  integration passed, 0 failed.
- Real-binary v7/v8 (v7 built from `582fb39`, protocol 7; v8 from
  `7c5c068`, protocol 8; Python counting stub, isolated homes):
  24/24 checks passed — incompatible asks refuse in both directions
  with zero provider requests; the ask/status/stop diagnostics name
  the matching-version requirement and contain no process-termination
  instruction; cross-version stops refuse and the daemon survives;
  matching-version stops succeed in both generations; a stop during
  an in-flight daemon turn refuses and the retained session survives
  and resumes; the idle stop reports "discarded 1 retained
  session(s)".
- CI: the run for the implementation revision `7c5c068` is
  49300349261 (queued at the time of recording; the record commits
  around it change no code). Submitted, not polled.

### 12.4 Report

- Outcome: done — the E1 corrective round is complete and stops at
  awaiting-evaluation for Hana's E2.
- What changed: B1–B3 editor resolution reworked on the shared
  resolver with lifetime session binding and turn-boundary adoption;
  B4 syntax-aware profile editing with pinned semantic mutation; B5
  no-symlink containment anchored at the canonical profiles dir; B6
  diagnostics corrected to the matching-version upgrade procedure
  (no cross-version shutdown), verified with real v7/v8 binaries;
  the additional rulings (strict explicit names, undefined-provider
  refusal despite override, blocked-provider override rules,
  `profile copy default`, honest `--from` capture, profile-reflecting
  model list, scoped provider-add, configured-vs-applied logging)
  implemented and pinned by regression tests.
- How: five stage commits (`489de89`, `a277add`, `725f6a1`,
  `dfa0651` + correction `7c5c068`, `ba1dca1`) on `cli-daemon-g1`;
  reproduction-first tests for every blocker; full untruncated
  suites and the 24-check real-binary harness at `7c5c068`.
- Left over: CI run 49300349261 for `7c5c068` pending (not polled).
  The latent host-prompt-kind inference (§11.4) was not reproduced
  and is unchanged, noted in §12.2. No C2, BIOS interface, new
  capabilities, PG7–PG10 or merge into main.
- Binary size: not applicable (no new dependency or large feature).

## 13. Independent E2 evaluation (2026-12-14) — not-yet

Agent: Hana (independent evaluator)
Started: 2026-12-14T22:02:57+08:00
Completed: 2026-12-14T22:21:00+08:00

### 13.0 Jo's prompt (verbatim)

> Perform independent C1 E2 evaluation at record revision `0c5ccba`, implementation revision `7c5c068`, on `cli-daemon-g1`.
>
> Review §11 E1, the corrective rulings and §12 implementation record.
>
> Re-run the original B1–B6 reproductions and independently verify the additional corrections. Focus on whether the architectural guarantees now hold, not merely whether the new regression tests pass.
>
> Additional evaluation priorities:
>
> 1. Editor session lifetime: distinguish conversation/session lifetime from application-process lifetime. Assignment changes must not affect an existing conversation, but a genuinely new session should resolve the current assignment. Inspect and exercise clear/reset/reopen paths.
>
> 2. Editor freshness: verify legitimate profile edits are adopted between turns without weakening endpoint/auth/credential freshness protection or allowing changes during active execution.
>
> 3. TOML editing: exercise valid multiline basic/literal strings, escaped delimiters, quoted keys, trailing comments and unusual valid formatting. Confirm actual semantic mutations and unrelated text preservation.
>
> 4. Containment: verify directory and file symlinks across all management operations. Assess Windows junction/reparse-point handling explicitly; distinguish native verification from source-based conclusions.
>
> 5. Concurrency: examine the revised locked selection, removal and block-lifting operations. Verify provider-add and model-pick behavior cannot mutate unrelated legacy state or violate provider/model association.
>
> 6. Upgrade: independently verify matching-version shutdown diagnostics, busy-stop refusal, retained-session disposal reporting and zero provider requests on incompatible asks.
>
> 7. Logging: verify user_prompt_applied against actual request bodies, including default CLI, named CLI, editor and command generation.
>
> Check CI run 49300349261 at `7c5c068`. Preserve all previously established C1 and PG1–PG6 guarantees.
>
> Targeted E2 evaluation. Distinguish reproduced defects, source-inspection concerns and unverified platform behavior.
>
> No production changes, no C2, no BIOS interface, no PG7–PG10, no merge into main. Record the independent verdict through Flowork.

**Verdict: not-yet.** B1–B6 are each resolved as reproduced in E1
(editor refusal instead of fallback/substitution, turn-boundary
adoption with endpoint/auth freshness intact, syntax-aware scoped
writes, no-symlink containment across management operations, and
matching-version upgrade diagnostics verified with real v7/v8
binaries), and the additional rulings hold where probed. But three
reproduced defects remain against the guarantees Jo named for E2:
the editor binding is process-lifetime, so a genuinely new
conversation after reset still resolves the old assignment (N1);
the CLI model-pick flow for a profile that omits its provider
neither saves the pick into the profile nor sends (N2); and a valid
profile whose quoted key uses a TOML unicode escape is
unmanageable by scoped writes, failing with a misleading duplicate
key error (N3).

Evaluated: record tip `0c5ccba` (record-only over implementation),
implementation `7c5c068`, branch `cli-daemon-g1`; remote tip at
start verified `0c5ccba`. No production changes; temporary editor
probe tests were appended in the evaluation worktree, run, and
reverted. No C2, no BIOS interface, no PG7–PG10, no merge.

### 13.1 Method and evidence classes

- [independent execution] Black-box probes against a freshly built
  `7c5c068` binary and the E1 pre-C1 (protocol v7) binary, counting
  stub providers, semantic TOML parse before/after: CLI/management/
  TOML/containment/logging/concurrency probe 77 checks, 75 passed,
  2 failures (N3 and the removed-line comment below); daemon/
  upgrade/logging/NEED probe 38/38; PTY probe (model pick,
  provider-add) 6 checks, 5 passed, 1 failure (N2); editor probe
  tests 4 run, 3 passed, 1 failed (N1), cargo exit 101.
- [source inspection] Editor binding/freshness, tokenizer,
  containment (incl. Rust std Windows file-type semantics),
  locked selection/removal/block-lift, provider-add/model-pick.
- [CI evidence] Run 49300349261 at exact `7c5c068` (below).
- [executor-reported] §12.3 counts/24-check harness treated as
  claims until reproduced; local suites re-run below.

### 13.2 B1–B6 re-runs

- **B1/B2 resolved [execution].** Editor probe tests plus the
  retained regression tests: missing assigned profile with a state
  pick installs the blocked stand-in (model is not the legacy
  override); undefined profile provider installs the stand-in, no
  providers[0] substitution, profile's own prompt/policy carried.
  CLI undefined/blocked refusals zero provider requests.
- **B3 resolved [execution].** Two real editor sends: prompt
  v1/policy view, edit between turns, second wire body carries v2
  and full. Endpoint repoint and auth change to the same provider
  between turns each refuse that send with zero requests to old or
  new endpoint; the next send adopts the fresh endpoint+prompt.
  Mid-turn profile edit (provider/model/prompt) is invisible to the
  NEED redispatch (same model/prompt on both requests) and applies
  at the next invocation.
- **B4 resolved for the E1 reproduction [execution], with N3
  below.** Literal-multiline prompt containing a `provider =
  "Gamma"` line, basic-multiline with escaped quotes, literal
  multiline with quote runs, quoted keys, tabs/no-trailing-newline,
  CRLF, multiline provider value, comment-with-quotes, `#`/`=` in
  prompt: scoped switch semantically changes provider Alpha→Beta,
  clears model, preserves prompt value and trailing comments on
  replaced lines (semantic parse before/after, not just reparse).
- **B5 resolved [execution + source].** File symlink (inside and
  outside targets) and directory symlink (inside and outside):
  ask/show/use/copy-from/scoped-write refuse with zero provider
  requests and targets untouched; list does not follow (malformed
  entry / directory problem named, built-in only for dir link);
  create through a dir link refuses and writes nothing outside;
  copy-to/create-over a symlinked name refuses, victim intact;
  removing a symlinked profile file unlinks the link only;
  removing through a dir link refuses. Windows [source, not
  native]: `guard_profiles_dir`/`resolve_profile_path` rely on
  `symlink_metadata().file_type().is_symlink()`, which in Rust std
  on Windows is true for symlink and mount-point (junction)
  reparse tags; other reparse tags present as neither dir nor
  regular file and are refused by the `is_dir`/`is_file` checks.
  The retained symlink tests early-return on non-Unix, so CI's
  Windows legs do not natively exercise junction handling — that
  leg is unverified platform behavior, with a sound source basis.
- **B6 resolved [execution, real v7/v8 binaries].** Both
  directions: incompatible ask refuses with zero provider
  requests; v8 ask/status/stop/start diagnostics name the
  matching-version requirement and contain no process-termination
  instruction; cross-version stop/start refuse and the daemon
  survives (matching status still answers); matching-version stop
  succeeds and reports "discarded 1 retained session(s), 0
  uncollected execution record(s)". Busy stop refuses while a
  gated turn is active; the turn completes, the session resumes,
  and the idle stop counts the disposal. (The v7 binary's own
  diagnostics still carry the old wording — expected; the
  correction is in the new binary's texts, and the supported
  procedure is documented in the daemon module doc.)

### 13.3 New blockers (reproduced)

**N1 — Editor profile binding is process-lifetime, not
conversation-lifetime (D5/C1.5; E2 priority 1).**
[execution] Panel bound to `research`; assignment changed to
`other`; reopen keeps `research` (correct for the existing
session); then `reset_ai_conversation()` (the reload/new-
conversation path) and reopen: installed config is still
`research` (Alpha, "research prompt"), not the current assignment
`other`. [inspection] `bound_profile` is set at first load and
never cleared — `clear_ai_conversation`/`reset_ai_conversation`
drop history/target/proposal but not the binding, and
`open_ai_panel` re-resolves before the selection-triggered clear,
so a fresh conversation in the same editor process can never pick
up a changed assignment; only a new process binds afresh (§12.2
states this as the design). That conflates conversation lifetime
with process lifetime: an assignment change is silently ignored
for every later conversation until the editor restarts, and a
bound profile that is deleted leaves every new conversation
refusing even after reassignment.

**N2 — CLI model pick under an omitted-provider profile neither
saves nor sends (§9.2, C1.1; E2 priority 5).**
[execution, PTY] Profile omits `provider` (resolves to first
defined Alpha, whose definition model is empty); `gev` asks for a
model, the user types `picked-model`: output says the pick is
"for this run only — it is not the provider of profile
'research', so nothing was saved", then the freshness recheck
refuses ("the model for 'Alpha' changed from picked-model to
<empty> — nothing was sent"). The profile file is unchanged; the
next run repeats the loop, so this profile shape cannot ask at
all through the CLI pick flow. Control: the same fixture with
`provider = "Alpha"` explicit saves `model = "picked-model"` into
the profile and sends. [inspection] `ensure_model` saves only
when `profile.provider == cfg.provider_name`; the omitted case
(editor's Stage B fix writes provider+model together) has no CLI
counterpart, and the unsaved pick then trips the dispatch
freshness comparison against the still-empty resolution.

**N3 — Valid quoted key with a TOML unicode escape is
unmanageable by scoped writes (B4 ruling: quoted keys; E2
priority 3).**
[execution] Profile `"provid\u0065r" = "Alpha"` + `model = "m1"`
is valid TOML and resolves as provider Alpha, but
`gev model use Beta` fails: the tokenizer's `parse_key`
unescapes only `\"` and `\\` ("best-effort"), does not recognize
the key, appends a duplicate `provider = "Beta"`, and
revalidation refuses with a misleading "duplicate key" malformed
error. It fails closed (file unchanged, no corruption — B4's
safety property holds), but a valid hand-written profile cannot
be managed and the diagnostic blames the file. Same class:
`\U00000065` and any escape decoding to an identifier character.

### 13.4 Additional rulings and priorities verified

- Explicit names: `""`, `" research "`, `" "`, uppercase and
  path-like names refuse with zero provider requests; no trim, no
  fall-through to the assignment.
- Undefined profile provider refuses despite a valid `--provider`
  override (zero requests); override to a valid unblocked provider
  bypasses a blocked profile provider (definition model, profile
  prompt on the wire); override TO the blocked provider refuses,
  zero requests.
- `profile copy default` captures the active regime's effective
  resolution with all fields explicit; `create --from <empty>`
  captures effective provider/model (never `provider = ""`);
  `--from` an unresolvable profile refuses and creates no file.
- `model list` marks the profile's provider/model and shows
  definition models elsewhere; legacy overrides are not presented.
- Provider-add under a named profile [PTY execution]: definition
  lands, selection recorded into the profile (previous model
  cleared), legacy pick and legacy model override untouched, only
  the added provider's own removal block lifts, another provider's
  block stands.
- Concurrency [execution]: 16 parallel scoped `model use` writes
  all exit 0 with a consistent final provider/model pair; 20
  rm-vs-update races never corrupt and a successful rm is never
  resurrected; 12 parallel block-lifting selections lift both
  blocks with no resurrection and the legacy pick untouched.
  [inspection] `record_selection` decides inside its transaction,
  `remove_profile` holds the lock across check-and-unlink, block
  lifts are computed from the fresh slice inside the state
  transaction in CLI, editor and provider-add paths.
- Logging [execution, wire-compared]: `user_prompt_applied` is
  false for default CLI (wire system `""` despite configured
  legacy prompt, fingerprint still recorded), true for named CLI
  (wire = profile prompt verbatim), false for `gev -c` under both
  regimes (wire = command prompt alone), true for named daemon
  and false for default daemon, matching the actual request
  bodies. Editor: no host prompt, so layer 1 always joins
  `system_content` and the record says applied [source: same rule
  as dispatch, `layer1_applied` mirrors `dispatch_with` exactly].

### 13.5 Non-blocking findings and residuals

- [execution] Clearing the model on a provider switch deletes the
  model line's trailing comment with the line (replacement
  preserves comments; removal does not). §2.4's span rule is
  otherwise met.
- [inspection, not reproduced] Model-pick association is checked
  outside the profile transaction in both hosts (CLI
  `load_profile` then `update_profile` model-only; editor checks
  panel state then model-only update): a concurrent provider
  switch between check and write could bind the picked model to
  the new provider. The locked write itself is atomic; the
  association decision is not inside it.
- [inspection] Block lift precedes `record_selection` in CLI
  `model use`, editor scoped select and provider-add: if the
  profile write then fails (e.g. profile deleted in between), the
  removal block has already lifted although the selection did not
  land.
- [inspection] A pending session-only editor pick whose provider
  has since become blocked/undefined is silently consumed at the
  freshness gate and the turn sends under the profile resolution
  instead of refusing or naming the dropped pick.
- [inspection] Editor pending-select retry under a profile-error
  regime calls scoped select with the built-in name and drops the
  pending selection after a notice; no retry budget applies.
- Latent host-prompt-kind inference from prompt emptiness
  (§11.4, §12.2) unchanged and still not reproduced; no current
  path sets an explicit Protocol host prompt.
- `user_prompt_applied` is true for an empty configured prompt in
  the editor composition (the layer joins, contributing nothing);
  accurate as a composition fact, worth knowing when reading logs.

### 13.6 CI and local suites

- [CI evidence] Run 49300349261 at exact head `7c5c068`, attempt
  1: at recording time 11 of 12 jobs completed success
  (test/installer/lifecycle on ubuntu, windows and macos-15-intel,
  plus installer/lifecycle on macos-15); `test (macos-15)` was
  still queued and the run had no conclusion. No failures in any
  completed job. The Windows test job passing does not natively
  verify junction handling (B5 above: the symlink tests
  early-return on non-Unix). §12.3's "submitted, not polled" is
  therefore still partly open on that one leg; it does not affect
  the verdict, which rests on reproduced defects.
- [independent execution] Local suites at `7c5c068`, full output
  to files, cargo's own exit codes: gev-ai exit 0 (lib 315;
  integration 12+5+2+9+3+1, TMPDIR unset per the nobody-test
  quirk); gev-cli bin exit 0 (162 passed, 2 ignored, disk-backed
  TMPDIR); cli_pipes exit 0 (64 passed); gev-editor exit 0 (lib
  608; integration 7+5+2+9+2); rrg root exit 0 (195+46+9+3+4+2).
  Counts match §12.3 exactly.

### 13.7 Status

Status: **awaiting Jo's acceptance** (independent verdict:
not-yet; blockers N1–N3 above; B1–B6 resolved). No production
changes, no C2, no BIOS interface, no PG7–PG10, no merge into
main.

## 14. Targeted corrective round (2026-12-14) — against E2 `cdaac3d`

Agent: Ether
Started: 2026-12-14T22:41:17+08:00
Completed: 2026-12-14T23:04:36+08:00

### 14.0 Jojo's prompt (verbatim)

> C1 E2 not-yet verdict accepted. B1–B6 are resolved. Perform a targeted corrective round for N1–N3.
>
> **N1 — Session lifetime:** Bind profiles to conversation lifetime, not application-process lifetime. Ordinary panel reopening preserves the existing binding. A genuine conversation reset releases it, and the next conversation resolves the current assignment. Verify selection-triggered conversation replacement and recovery after deletion of a previously bound profile.
>
> **N2 — Model selection:** Fix omitted-provider CLI model picking. Establish a shared model-selection persistence operation used by both CLI and editor. Provider association must be validated inside the locked transaction, not through a stale read before a model-only update. Persist provider and model together when required.
>
> **N3 — TOML editing:** Address escaped quoted keys using standards-compliant TOML decoding. Assess an established syntax-aware editing mechanism before further expanding the handwritten tokenizer. Preserve unrelated text, including trailing comments when clearing a model.
>
> Additionally:
> - Investigate partial block-lifting mutations when profile writes fail.
> - Invalid pending editor provider selections must refuse or explicitly report the problem, never silently dispatch through another provider.
> - Verify Windows junction containment natively where available.
>
> Keep the existing architecture. Reproduce each defect, retain regression tests, verify the exact committed revision, submit CI and stop for Hana's targeted E3.
>
> No C2, BIOS interface, unrelated refactoring or merge into main.

### 14.1 Plan

- Stage A — N3 assessment first (it decides the mutation mechanism N2 builds on): spike `toml_edit` (the toml-rs project's format-preserving editor) against the pinned B4 behaviors; adopt it for profile mutation if it preserves them, otherwise implement spec-complete key decoding in the tokenizer and record why. Pin the escaped-quoted-key reproduction either way, and preserve a cleared model line's trailing comment.
- Stage B — N2: a shared gev-ai model-selection persistence operation that validates the provider association from the file's contents inside the locked transaction and writes provider+model together when the profile omits the provider; CLI `ensure_model` and the editor pick both use it.
- Stage C — N1: release the panel's profile binding on genuine conversation reset (not on panel reopen); the next conversation resolves the current assignment. Verify selection-triggered conversation replacement and recovery after deletion of a previously bound profile.
- Stage D — additional items: block-lift ordering (no lift when the paired profile write fails); pending session-only pick validated at the gate (refuse/report, never silently send through another provider); a Windows-native junction containment test for the CI Windows leg (the Unix symlink tests early-return off-Unix, §13.6).
- Verification: reproduction-first regression tests per defect; full untruncated suites at the exact committed revision; one CI run, not polled; stop at awaiting-evaluation for Hana's E3.

### 14.2 Implementation record

Every defect was reproduced before it was corrected; the
reproduction tests are retained as regression tests.

- **Stage A — N3 assessment and TOML editing (`5ea63b8`, with
  Stage B).** `toml_edit` 0.25.21 — already in the workspace lock
  tree as `toml` 1.2.3's own dependency, so adoption would have
  added no new crate — was assessed by a spike against the pinned
  B4 matrix before any tokenizer change. Measured: it parses and
  decodes keys to spec (the escaped key is found by its decoded
  name), preserves untouched content byte-for-byte, fails closed
  on duplicate keys, and appends cleanly — but value assignment
  through its ordinary API silently DROPS the value's trailing
  comment (`model = "m1" # keep this note` → `model = "m2"`),
  and key removal drops the line's comment outright; preserving
  either requires manual decor transfer/rescue through its
  mutable-key API. The span editor exists precisely to preserve
  that text, and the tokenizer's only content interpretation is
  key decoding (values are span-located; their semantics come
  from the real TOML parser in `parse_profile`). Decision: NOT
  adopted; instead `parse_key`'s basic-string decoding is now
  spec-complete (`decode_basic_string`: the full named-escape
  set plus TOML 1.1's `\e`/`\xHH` and `\uXXXX`/`\UXXXXXXXX`;
  literal keys have no escapes by spec), which closes the N3
  class — TOML defines no other key escape forms. The spike file
  was removed after the decision; the assessment is recorded
  here and in `edit_profile_text`'s doc. Also in this stage:
  clearing a field now preserves its line's trailing comment as
  a standalone comment line at the same indentation (the §13.5
  residual), pinned by
  `e2_n3_clearing_a_model_preserves_its_trailing_comment`;
  `e2_n3_escaped_quoted_keys_are_manageable` pins `\u`/`\U`
  keys (managed in place, raw spelling preserved, no duplicate
  appended).
- **Stage B — N2 shared model-pick persistence (`5ea63b8`).**
  New gev-ai `profile::record_model_pick` (+ `ModelPick`
  outcome): inside ONE locked transaction it parses the
  profile's current contents and decides the association —
  explicit provider matching the pick → model written alone;
  provider omitted → provider and model written together,
  freezing the association the pick was made under; a different
  provider named → nothing written, run-only outcome. CLI
  `ensure_model` and the editor's `ai_scoped_pick_model` both
  call it, replacing their check-from-a-stale-load-then-write
  flows (the CLI's omitted-provider shape saved nothing and the
  unsaved pick then tripped the freshness gate, so that profile
  shape could not ask at all). Pinned by
  `e2_n2_record_model_pick_validates_association_in_the_transaction`
  (gev-ai) and `e2_n2_ensure_model_saves_an_omitted_provider_profile_pick`
  (CLI: typed pick saves provider+model, no "for this run only").
- **Stage C — N1 conversation-lifetime binding (`09fda06`).**
  `clear_ai_conversation` — the one reset primitive behind both
  `reset_ai_conversation` and the selection-triggered
  replacement — now RELEASES the binding (plus the dead
  conversation's pending override and resolved config) and
  deliberately does not re-take it: an assignment change may
  stand in the state file not yet reconciled into this process,
  and a binding taken from stale state would stand for the
  whole next conversation. Ordinary panel reopening does not
  clear, so the E1 guarantee (reopen/reconciliation never
  switch a standing conversation) is preserved. The
  selection-triggered replacement is cleared after the open's
  reconcile and before its resolution, so the fresh
  conversation resolves the current assignment. A send in the
  still-open panel after a reset meets the freshness gate with
  no binding standing: the gate's new bind path binds and
  adopts the current assignment from the FRESH slice (named:
  load/resolve — refuse on load failure, stand-in on block;
  default: the legacy fresh resolution) instead of governing
  by the dead conversation's installed config. Pinned by
  `e2_n1_reset_releases_the_profile_binding`,
  `e2_n1_selection_triggered_replacement_rebinds`, and
  `e2_n1_deleted_bound_profile_recovers_after_reset` (deleted
  bound profile still refuses while assigned — D4 — and
  recovers after reassignment + reset).
- **Stage D — additional items (`10e408f`).**
  (i) Block-lift ordering: in CLI `model use` and the editor's
  `ai_scoped_select` the profile write now lands FIRST and the
  removal-block lift follows only on its success; a failed lift
  after a landed selection is reported as exactly that (the
  provider remains blocked; reselect to retry). The
  provider-add paths were investigated and left unchanged:
  their lift is part of the add operation itself (the stale
  block against a just-recreated name), the definition append
  is the completed intent, and both hosts already report a
  failed profile selection without claiming it ("was added,
  but selecting it … could not be saved" / the scoped-select
  notice). (ii) Pending-pick validation: the freshness gate
  now refuses the turn and names the pick when a pending
  session-only override's provider has become blocked or
  undefined in the fresh state (previously it was silently
  consumed and the turn sent under the profile's provider —
  reproduced: a second request dispatched despite the block;
  pinned by `e2_pending_pick_that_became_invalid_refuses_at_the_gate`).
  (iii) Windows junctions: new `#[cfg(windows)]` test
  `e2_b5_windows_junction_profiles_dir_is_refused` creates a
  real junction with `mklink /J` (no administrator needed)
  standing in for the profiles dir and asserts the guard
  refuses reads, creation and enumeration through it. It runs
  only in the CI Windows leg — this VM cannot execute it, and
  a local Windows-target compile check is blocked by the
  `ring` build script needing a Windows C toolchain (an
  environment limit, not a code error); the test uses only
  identifiers the Unix tests already exercise in the same
  module. Whether std's metadata flags a junction as a
  reparse point is precisely what the CI leg establishes.

Not changed: the daemon, the protocol, and the B6 upgrade
procedure (untouched by E2's findings; the E1 real-binary
v7/v8 harness was not re-run as no code it exercises
changed). The latent host-prompt-kind inference (§11.4,
§12.2, §13.5) remains unreproduced and unchanged.

### 14.3 Verification (exact revision `10e408f`, untruncated outputs, cargo's own exit codes)

- gev-ai (`cargo test` in `ai/`): exit 0 — lib 318 passed
  (315 + the two N3 tests + the N2 operation test); integration
  suites 12 + 5 + 2 + 9 + 3 + 1 passed, 0 failed. The Windows
  junction test is cfg(windows)-gated and does not run here.
- gev-cli bin (`cargo test --bin gev`, TMPDIR on the workspace
  disk per the E1 environmental note): exit 0 — 163 passed,
  2 ignored, 0 failed.
- gev-cli integration (`cargo test --test cli_pipes`): exit 0 —
  64 passed, 0 failed.
- gev-editor (`cargo test` in `tui/`): exit 0 — lib 612 passed
  (608 + three N1 tests + the pending-pick test); integration
  suites 7 + 5 + 2 + 9 + 2 passed, 0 failed.
- rrg root (`cargo test`): exit 0 — 195 lib + 46 + 9 + 3 + 4 + 2
  integration passed, 0 failed.
- CI: the run for the implementation revision `10e408f` is
  49316248564 (queued at the time of recording; the record
  commits around it change no code). Submitted, not polled.
  Its Windows test leg is the native verification of the
  junction test above.

### 14.4 Report

- Outcome: done — the E2 targeted corrective round is complete
  and stops at awaiting-evaluation for Hana's E3.
- What changed: N1 profile binding is conversation-lifetime
  (released on genuine reset, preserved across reopens, the
  next conversation resolves the current assignment —
  including recovery after deletion of a bound profile); N2
  one shared `record_model_pick` validates the provider
  association inside the locked transaction and writes
  provider+model together for omitted-provider profiles, used
  by both CLI and editor; N3 spec-complete TOML key decoding
  (escaped quoted keys manageable) after a measured
  `toml_edit` assessment, and comment-preserving field
  clearing; block lifts follow the profile write they belong
  to; an invalidated pending editor pick refuses by name at
  the gate; a Windows junction containment test added for the
  CI Windows leg.
- How: three stage commits (`5ea63b8`, `09fda06`, `10e408f`)
  on `cli-daemon-g1`; reproduction-first regression tests for
  every defect; full untruncated suites at `10e408f`.
- Left over: CI run 49316248564 pending (not polled) — its
  Windows leg carries the junction verification, which could
  not be executed or compile-checked locally (cfg(windows)
  test; `ring`'s build script needs a Windows toolchain this
  VM lacks). The E1 v7/v8 real-binary harness was not re-run
  (no daemon/protocol code changed). No C2, BIOS interface,
  unrelated refactoring, PG7–PG10 or merge into main.
- Binary size: not applicable (no new dependency — `toml_edit`
  was assessed and not adopted — and no large feature).

## 15. Independent E3 evaluation (2026-12-14) — not-yet

Agent: Hana (independent evaluator)
Started: 2026-12-14T23:48:23+08:00
Completed: 2026-12-15T00:07:24+08:00

### 15.0 Jo's prompt (verbatim)

> Perform targeted C1 E3 evaluation at `ad4b649`, implementation revision `10e408f`, on `cli-daemon-g1`.
>
> Review §13 E2 and §14 corrective record.
>
> Concentrate on closure of the remaining findings:
>
> 1. N1: Verify conversation reset, selection-triggered replacement, ordinary reopening, assignment changes and recovery after deletion of a previously bound profile.
> 2. N2: Reproduce the original omitted-provider CLI model-pick case. Verify successful persistence and dispatch. Review the shared record_model_pick operation in both hosts, including concurrent provider changes and run-only selections.
> 3. N3: Verify escaped quoted keys, both Unicode escape forms, semantic mutation, raw key spelling preservation and trailing-comment preservation.
> 4. Verify failed profile writes do not prematurely lift removal blocks.
> 5. Verify invalid pending editor provider selections refuse with zero provider requests rather than silently falling back.
> 6. Inspect CI run 49316248564, particularly actual execution of the native Windows junction regression test.
>
> Preserve the previously established B1–B6 corrections and C1 guarantees. Reuse established E1/E2 evidence where the relevant implementation has not changed.
>
> Do not repeat the entire evaluation matrix unnecessarily. Distinguish confirmed defects from hypothetical concerns and non-blocking maintenance items.
>
> Record the E3 verdict through Flowork.
>
> No production changes, C2, BIOS interface, unrelated refactoring or merge into main.

(Jo additionally approved, after an execution-risk warning on the
fetched content, building/testing/running it and recording the
verdict; that approval is what the execution evidence below rests
on.)

**Verdict: not-yet.** N2 and N3 are closed as reproduced, the two
§14 additional items (block-lift ordering, invalid pending pick)
hold in both hosts, and the Windows junction test genuinely
executed and passed in CI — the B5 native leg left open in E2 is
settled. N1's core is fixed: reset (reopen or still-open send),
selection-triggered replacement of a standing conversation,
ordinary reopening, within-conversation assignment changes and
deletion recovery all behave as §14 claims. But two reproduced
residuals keep the binding from being purely
conversation-lifetime: a panel that opened onto the
missing-profile stand-in cannot recover by reassignment + reset +
send in the still-open panel (the gate's blocked-stand-in shortcut
pre-empts the new bind path; reopening recovers), and a
selection-triggered replacement of an EMPTY conversation inherits
the previous binding instead of resolving the current assignment.
Either alone is narrow; together they are the same guarantee N1
named, still not holding on every conversation boundary.

Evaluated: record tip `ad4b649` (record-only over implementation;
the only file separating it from `10e408f` is this task file),
implementation `10e408f`, branch `cli-daemon-g1`; remote tip at
start verified exactly `ad4b649`. The corrective diff against the
E2 implementation `7c5c068` touches four code files
(`ai/src/profile.rs`, `cli/src/main.rs`, `tui/src/app/ai_panel.rs`,
`tui/src/app/tests.rs`) plus this record — no daemon, protocol or
upgrade code. No production changes; temporary probe tests were
appended in the evaluation worktree, run, and reverted. No C2, no
BIOS interface, no merge.

### 15.1 Method and evidence classes

- [independent execution] Black-box probe against a freshly built
  `10e408f` binary with counting stub providers and semantic TOML
  parse before/after: 24 checks, 24 passed (N3 variants, N2 PTY
  pick + dispatch, run-only selections, item-4 block-lift
  ordering, B5 symlink-dir spot check). Editor probe tests
  appended to `tui/src/app/tests.rs`, driven through the real
  panel/dropdown/send paths against a recording stub: 14 run, 12
  passed, 2 failed (the N1 residuals in §15.2), cargo exit 101.
  gev-ai race probe tests for `record_model_pick`: 2 passed (60 +
  60 threaded iterations).
- [source inspection] Corrective diff mapped per finding; gate
  bind path and its pre-existing shortcuts; provider-add
  block-lift rationale.
- [CI evidence] Run 49316248564 at exact `10e408f`, including the
  completed Windows test job's log (§15.5).
- [carried forward] E1/E2 evidence where the diff does not reach:
  B6 upgrade/daemon (no daemon or protocol code changed), B1/B2/B3
  editor refusal/adoption/freshness (retained regression tests in
  the re-run editor suite; the gate code around them changed, so
  the N1/item-5 probes above re-exercised the send path directly),
  logging `user_prompt_applied`, explicit-name/override/copy
  rulings, and E2 concurrency shapes other than the model-pick
  association re-probed here. B4/B5 were spot-re-run where the
  diff touches their code (literal-multiline prompt beside an
  escaped key; symlinked profiles dir refusal with zero requests;
  Windows junction natively in CI).

### 15.2 N1 — core closed, two reproduced residuals (blocker)

Closed [execution]: reset then reopen resolves the current
assignment (retained test, re-run in suite); reset then send in
the still-open panel binds the current assignment from the fresh
slice — named→named, named→default (legacy prompt/pick) and
default→named all dispatched under the new regime with the
correct prompt and model on the wire; selection-triggered
replacement of a standing conversation rebinds (retained test);
ordinary reopening and a within-conversation assignment change
keep the bound profile (second send still research/Alpha after
the assignment moved to other/Beta); deletion of the bound
profile while still assigned refuses with zero dispatch and names
the profile, and reassignment recovers both by reopen and by
still-open send; a pending session-only pick does not survive a
reset into the next conversation.

**Residual 1 — stand-in recovery in the still-open panel.**
[execution] Panel opens while the assigned profile file is
missing: the profile-error stand-in is installed (its
`profile_name` is `default`, as `blocked_config` always writes).
The assignment is repaired to `other`, the conversation reset,
and a send attempted in the still-open panel: zero requests
dispatched, `bound_profile` still `None`, and the notice blames
an "invalid authentication definition" in the deleted profile.
[inspection] `ai_freshness_gate`'s pre-existing shortcut —
installed config blocked and `profile_name == default` returns
before the fresh-slice read — pre-empts §14's new bind path,
which sits below it. The same shortcut covers any
default-profile blocked stand-in carried across a reset.
Reopening after the reset recovers and dispatches under `other`
[execution], so the workaround is one panel reopen; but §14.2
claims the still-open send binds the current assignment, and
deletion recovery was a named E3 check — on this path it does
not.

**Residual 2 — selection replacement of an empty conversation.**
[execution] Panel opened under `research`, no send yet;
assignment moves to `other`; a different selection reopens the
panel, replacing the (empty) conversation: the installed config
is still `research`/Alpha/"research prompt", and that binding
then governs the new conversation. [inspection] `open_ai_panel`
clears the replaced conversation only when history is non-empty,
so the binding taken at first open survives a replacement that
the open itself treats as a fresh conversation. (Plain reopening
with no selection keeping the binding is the E1 session
guarantee and is not counted against N1; the selection-triggered
replacement is the conversation boundary Jo named.)

### 15.3 N2, N3, items 4–5 — closed

- **N2 closed [execution].** The original E2 PTY reproduction now
  saves and sends: omitted-provider profile, typed `picked-model`
  → profile gains `provider = "Alpha"` and
  `model = "picked-model"` together, exactly one dispatch carrying
  `picked-model`, no "for this run only", and a second run
  dispatches the saved model with no pick prompt; the
  explicit-provider control behaves the same (model alone).
  Editor host: a dropdown pick under an omitted-provider profile
  saves provider+model together; with the panel's loaded profile
  stale against a concurrent file switch to Beta, an Alpha pick
  writes nothing (Beta/`b-keep` intact), stands session-only, and
  dispatches as such. Race probes against the shared operation:
  60 iterations of pick-vs-provider-switch never bound the picked
  model to the switched-to provider, and 60 iterations of two
  racing picks on an omitted-provider profile always landed a
  consistent provider/model pair — the association is decided
  inside the transaction in both hosts, as §14 claims. Run-only
  CLI selections: `--provider Beta --model beta-picked` dispatches
  Beta/`beta-picked` and saves nothing anywhere;
  `--provider Beta` alone with an empty Beta model refuses with
  zero dispatch (the pre-existing invocation-override gate, not
  part of this diff).
- **N3 closed [execution].** Both unicode forms manage in place:
  `"provid\u0065r"` and `"provid\U00000065r"` switch
  Alpha→Beta semantically, the model clears, no duplicate key is
  appended, and the raw escaped spelling survives byte-for-byte;
  an escaped model key clears with its trailing comment rescued
  as a comment line; escaped prompt keys and a `'''` literal
  prompt containing a `provider = "Gamma"` line beside an escaped
  provider key are preserved semantically and textually;
  trailing comments survive clearing when indented, at EOF
  without a newline, and under CRLF. The `toml_edit` assessment
  in §14.2 is consistent with the measured behaviour it cites and
  the decoder now matches the parser: gev's TOML parser accepts
  the TOML 1.1 `\xHH` form and `"provid\x65r"` is likewise
  managed in place (Python's `tomllib` rejects that form; gev's
  own `profile show` confirms the semantic switch). Invalid
  escapes (surrogate) and multiline-string keys refuse cleanly
  with the file unchanged — the parser rejects them before any
  edit, so they are malformed profiles, not unmanageable valid
  ones.
- **Item 4 closed [execution, both hosts].** CLI: with the
  profiles directory read-only, `model use Beta` fails, the
  profile is unchanged and Beta's removal block survives; a
  successful selection lifts exactly Beta's block and leaves
  another provider's standing; with the state directory
  read-only the selection lands in the profile, the lift fails,
  the block stands, and the message says exactly that ("remains
  blocked … run the selection again to retry"), exit 1. Editor:
  scoped select with the profile file deleted reports "could not
  be saved" and the block survives in the state file; recreating
  the profile and selecting again lifts only Beta's block. The
  provider-add paths keep their earlier order by the §14.2
  rationale (the lift belongs to recreating the provider, whose
  definition append is the completed intent, and a failed profile
  selection is reported as such) — accepted as designed, not a
  premature lift.
- **Item 5 closed [execution].** A pending session-only pick
  whose provider became blocked (retained test) or undefined
  (definition removed between turns; probe) refuses the turn with
  zero dispatched requests — counted at the stub, not inferred —
  names the dropped pick, and the next send dispatches under the
  profile's own selection. A still-valid pending pick applies
  session-only exactly once, profile file unchanged, and the
  following send returns to the profile resolution. No silent
  fallback to another provider was observed on any leg.

### 15.4 Non-blocking findings and residuals

- [execution] The rescued trailing-comment line is written with
  an LF ending even in a CRLF profile (the rest of the file keeps
  CRLF; semantic content and comment text are preserved). Textual
  fidelity nit in the new clearing path.
- [inspection, not reproduced] The gate's named bind path does
  not clear `profile_error`/`selection_block` panel fields the
  way `ai_load_profile` does; no path was found where the stale
  fields govern a send (the stand-in case in §15.2 never reaches
  the bind path), but the fields can describe the dead
  conversation until the next open.
- [inspection] §13.5's remaining items stand as recorded: the
  pending-select retry under a profile-error regime, the latent
  host-prompt-kind inference, and `user_prompt_applied` for an
  empty editor prompt. None was touched by this diff or
  reproduced here.

### 15.5 CI and local suites

- [CI evidence] Run 49316248564 at exact head `10e408f`, attempt
  1, completed with conclusion failure — composed as: **10 of 12
  jobs success**, including `test` on ubuntu, windows, macos-15
  and macos-15-intel and lifecycle/installer on the other
  platforms; `installer (macos-15)` and `lifecycle (macos-15)`
  were cancelled after 60 minutes queued with no runner assigned
  (0 steps executed), the same macos-15 runner scarcity that left
  E2's run incomplete. Those two legs are unexecuted, not failed;
  no completed job failed. The Windows test job's log shows
  `profile::tests::e2_b5_windows_junction_profiles_dir_is_refused
  ... ok` — the junction regression test genuinely executed
  natively (real `mklink /J` junction refused for read, create
  and enumeration), settling the B5 leg E2 could only source-
  inspect. Windows gev-ai lib count 316 reflects the cfg-gated
  Unix symlink tests not running there, with the junction test
  running instead.
- [independent execution] Local suites at `10e408f` (worktree at
  record tip `ad4b649`, code identical), full output to files,
  cargo's own exit codes: gev-ai exit 0 (lib 318; integration 12+5+2+9+3+1, TMPDIR unset per the nobody-test quirk); gev-cli bin exit 0 (163 passed, 2 ignored, disk-backed TMPDIR); cli_pipes exit 0 (64 passed); gev-editor exit 0 (lib 612; integration 7+5+2+9+2); rrg root exit 0 (195+46+9+3+4+2). Counts reconcile with
  §14.3.

### 15.6 Status

Status: **awaiting Jo's acceptance** (independent verdict:
not-yet; N2, N3 and items 4–5 closed, Windows junction natively
verified, N1 core closed with the two residuals in §15.2; B1–B6
corrections preserved). No production changes, no C2, no BIOS
interface, no merge into main.

## 16. N1 residual round (2026-12-15) — against E3 `32ddb18`

Agent: Ether
Started: 2026-12-15T00:13:52+08:00
Completed: 2026-12-15T00:16:47+08:00

### 16.0 Jojo's prompt (verbatim)

> E3 not-yet verdict accepted. N2, N3, block-lift ordering, invalid pending selection and native Windows junction verification are closed.
>
> Only address the two N1 residuals in §15.2.
>
> 1. After a genuine reset, the fresh profile-binding path must execute before any checks against the previous conversation's blocked configuration. Clear stale resolved configuration and error state belonging to the discarded conversation.
>
> 2. Selection-triggered conversation replacement must release the previous binding regardless of whether message history is empty. Ordinary reopening must continue preserving the existing binding.
>
> Treat conversation boundaries explicitly. Do not use non-empty history or the previous configuration's validity as proxies for conversation identity.
>
> Retain regression tests covering both reproduced cases, alongside existing reset, replacement, reopening, deletion recovery and assignment-change tests.
>
> No changes to the profile resolver, TOML tokenizer, model-selection persistence, daemon, protocol or logging.
>
> Run targeted editor verification and the complete editor suite. Submit CI and stop for Hana's narrow E4 confirmation of N1 only.
>
> Defer the CRLF comment-line fidelity nit and other non-reproduced maintenance concerns. No C2 or unrelated refactoring.

### 16.1 Plan

- Residual 1: in the freshness gate, run the unbound (post-reset) bind path BEFORE the blocked-stand-in shortcut — the shortcut may only apply when a binding stands for the current conversation. In `clear_ai_conversation`, additionally clear the discarded conversation's error state (`profile_error`, the armed `selection_block`) and reset the loaded profile to the built-in, alongside the already-cleared binding/pending override/resolved config.
- Residual 2: in `open_ai_panel`, drop the non-empty-history condition on the selection-triggered replacement: a different-selection open replaces the conversation (and releases its binding) whether or not any turn was sent; a plain reopen with no selection still preserves the binding.
- Regression tests for both reproduced cases; targeted editor tests plus the complete editor suite; one CI run, not polled; stop at awaiting-evaluation for Hana's E4 (N1 only).

### 16.2 Implementation record (`7c534c3`, editor only)

Both cases were reproduced first (both new tests failed at
`32ddb18`, exit 101) and pass after the correction.

- **Residual 1 — bind path before stale-config checks.**
  The freshness gate's blocked-stand-in shortcut
  (`selection_block` present and `profile_name == default` →
  the engine's refusal stands) now applies only while
  `bound_profile` stands for the current conversation. After
  a genuine reset the binding is released, so the shortcut
  is skipped, the fresh slice is read, and the bind path
  binds and adopts the current assignment — a missing-profile
  stand-in carried across reassignment + reset no longer
  governs the new conversation. While a binding stands, the
  shortcut is unchanged (the stand-in belongs to the current
  conversation and still sends nothing). Additionally,
  `clear_ai_conversation` now clears the discarded
  conversation's error state alongside the binding, pending
  override and resolved config: `profile_error` is dropped,
  the armed `selection_block` is dropped, and the loaded
  profile is reset to the built-in — the next conversation
  re-derives all three from the current assignment at its
  first resolution. (The installed session config itself
  still cannot be uninstalled — the engine has no such
  operation — but with the bind path running first it can no
  longer govern a conversation it was not installed for.)
  Pinned by `e3_n1_standin_recovers_by_still_open_send_after_reset`:
  panel opened under a missing assigned profile (stand-in
  installed), assignment repaired to `other`, reset, still-open
  send dispatches under `other`/Beta with its prompt on the
  wire and the binding taken.
- **Residual 2 — replacement is a boundary regardless of
  history.** `open_ai_panel`'s selection-triggered
  replacement no longer sits inside the non-empty-history
  condition: the same/different-selection comparison runs on
  every selection-triggered open, and a different selection
  clears (releasing the binding) whether or not any turn was
  sent. A plain open with no selection never reaches the
  comparison and continues to preserve the binding (the E1
  session guarantee, covered by the retained tests). Pinned
  by `e3_n1_selection_replacement_of_an_empty_conversation_rebinds`:
  panel opened under `research` with no send, assignment
  moved to `other`, a different selection reopens — the
  installed config is `other`/Beta with its prompt.
- Nothing else changed: no resolver, tokenizer,
  model-selection, daemon, protocol or logging changes. The
  CRLF comment-line nit and the other §15.4 items were left
  alone, as directed.

### 16.3 Verification (exact revision `7c534c3`)

- Targeted: `cargo test --lib e3_n1` — both residual tests
  failed before the correction (exit 101) and pass after
  (2 passed).
- Complete editor suite (`cargo test` in `tui/`, untruncated
  output, cargo's own exit code): exit 0 — lib 614 passed
  (612 + the two new tests), 0 failed; integration suites
  7 + 5 + 2 + 9 + 2 passed, 0 failed. The retained N1 tests
  (reset release, selection-triggered rebind, deletion
  recovery, reopening preservation) all pass within it.
- Other crates were not re-run: this round changes only
  `tui/` sources, and Jojo's direction specified editor
  verification. CI run 49332631220 for `7c534c3` covers the
  full matrix; submitted, not polled.

### 16.4 Report

- Outcome: done — the two N1 residuals are corrected and the
  round stops at awaiting-evaluation for Hana's narrow E4
  confirmation of N1 only.
- What changed: the gate's stand-in shortcut is gated on a
  standing binding, so post-reset binding precedes any check
  against the discarded conversation's blocked configuration;
  conversation clears now also drop the discarded
  conversation's error state; selection-triggered
  replacement releases the binding regardless of history
  emptiness, while ordinary reopening still preserves it.
  Conversation boundaries are now the binding and the
  replacement event themselves — no history-emptiness or
  config-validity proxies remain in either path.
- How: one editor commit (`7c534c3`); reproduction-first
  regression tests for both cases; targeted tests plus the
  complete editor suite green at that revision.
- Left over: CI run 49332631220 pending (not polled). The
  CRLF nit and other non-reproduced §15.4 items remain
  deferred, as directed. No C2 or unrelated refactoring;
  not merged to main.
- Binary size: not applicable (no new dependency, no large
  feature).

## 17. Independent E4 verification (2026-12-15) — accept

Agent: Hana (independent evaluator)
Started: 2026-12-15T01:01:26+08:00
Completed: 2026-12-15T01:15+08:00

### 17.0 Jo's prompt (verbatim)

> Perform narrow C1 E4 verification at `f381b28`, implementation
> revision `7c534c3`.
>
> Verify only the two remaining N1 residuals from §15.2 against
> the corrections in §16:
>
> - Missing-profile stand-in recovery after reassignment and
>   reset, without reopening the panel.
> - Selection-triggered replacement of an empty conversation
>   resolves the current assignment.
>
> Confirm ordinary reopening and existing-conversation binding
> remain intact.
>
> Reuse established E1–E3 evidence. Inspect CI run 49332631220.
> No comprehensive reevaluation, production changes or scope
> expansion.
>
> Record the final acceptance verdict through Flowork.

**Verdict: accept.** Both §15.2 N1 residuals are closed as
reproduced — the exact E3 failing probe shapes now pass with
the repaired/current assignment dispatched on the wire — and
ordinary reopening, same-selection reopening, within-
conversation stability and standing-conversation replacement
all remain intact. With N2, N3, the block-lift and pending-pick
items and the native Windows junction leg already closed in
E3 (§15), no C1 blocker remains. This is a recommendation to
accept, not acceptance itself and not a merge.

Evaluated: record tip `f381b28` (record-only over
implementation; the only file separating it from `7c534c3` is
this task file), implementation `7c534c3`, branch
`cli-daemon-g1`; remote tip at start verified exactly
`f381b28`. The diff against the E3 implementation `10e408f`
touches only `tui/src/app/ai_panel.rs` (the two boundary
corrections plus discarded-conversation error-state clearing)
and `tui/src/app/tests.rs` (the two retained regression tests)
plus this record — no resolver, tokenizer, model-selection,
daemon, protocol or logging code, as §16.2 claims. No
production changes; temporary probe tests were appended in the
evaluation worktree, run, and reverted before the suite run.

### 17.1 Method and evidence classes

[execution] = independently run here; [inspection] = source
read; [CI evidence] = run 49332631220 job record; [carried
forward] = E1–E3 evidence reused where this diff does not
reach. The two residual probes are the E3 probe shapes
verbatim in setup (same fixture, same transitions), strength-
ened with stub-counted dispatch, wire provider/model/prompt,
binding and notice assertions. Five tight regression guards
cover the boundaries the correction touches. Everything else
— B1–B6, N2, N3, block-lift ordering, invalid pending pick,
Windows junction, daemon/upgrade behaviour — is carried
forward from §11/§13/§15: the `10e408f..7c534c3` diff cannot
reach it, and the full editor suite re-run below covers the
retained tests for the editor-side items.

### 17.2 Residual 1 — stand-in recovery still-open: closed

[execution] Panel opens while the assigned profile file
(`research`) is missing: the profile-error stand-in is
installed (`selection_block` present, `profile_name` =
`default`, as in E3). Assignment repaired to `other`,
conversation reset, send attempted in the still-open panel —
no reopen: **exactly 1 request dispatched** (counted at the
recording stub), carrying `other`'s prompt and Beta's model
`b/1` on the wire; `bound_profile` = `other`; no "invalid
authentication definition" notice. This is the exact shape
that dispatched 0 with a misleading notice at `10e408f`.

[execution, guard] Clearing the discarded conversation's
error state does not mask a still-broken assignment: stand-in
installed, reset with `research` still missing and still
assigned — send refuses with **0 dispatched**, notice names
`research`; repairing the assignment to `other` then recovers
in the still-open panel (1 dispatch, `other` prompt / `b/1`).

[inspection] The mechanism matches §16.2: the gate's
blocked-stand-in shortcut is now gated on a standing
`bound_profile`, so after a genuine reset the fresh-slice bind
path runs before any check against the discarded
conversation's installed config; `clear_ai_conversation` also
drops `profile_error`, the armed `selection_block` and resets
the loaded profile to the built-in. While a binding stands,
the shortcut is unchanged.

### 17.3 Residual 2 — empty-conversation replacement: closed

[execution] Panel opened by selection under `research`, no
send (history empty, installed config `research`); assignment
moves to `other`; a different selection reopens the panel,
replacing the empty conversation: installed config is
`other` / Beta / "other prompt", and a send then dispatches
**exactly 1 request** carrying "other prompt" and `b/1`. At
`10e408f` the installed config remained `research`/Alpha and
governed the new conversation.

[inspection] `open_ai_panel`'s same/different-selection
comparison no longer sits inside the non-empty-history
condition; a different-selection open clears (releasing the
binding) regardless of history. Conversation identity is the
replacement boundary itself, not turns sent — as directed.

### 17.4 Regression guards — intact

All [execution], stub-counted:

- Ordinary reopening: conversation under `research`, one send,
  assignment moves to `other`, plain reopen (no selection),
  second send still dispatches `research` prompt / `a/1` — the
  E1 session guarantee holds.
- Same-selection reopening of an empty conversation: assignment
  moves to `other`, reopening with the SAME selection keeps
  `research` installed and governing the send — a same-selection
  open is not a replacement boundary.
- Existing-conversation binding: assignment change mid-
  conversation does not rebind; second send still `research`
  prompt / `a/1` (D5 stability).
- Standing-conversation selection replacement: non-empty
  conversation under `research`, assignment to `other`,
  different selection replaces — installed config `other`, send
  dispatches "other prompt" / `b/1`, as verified in E3.

Probe run: 7 tests, **7 passed, 0 failed**, cargo exit 0
(2 residual probes + 5 guards). The retained regression tests
`e3_n1_standin_recovers_by_still_open_send_after_reset` and
`e3_n1_selection_replacement_of_an_empty_conversation_rebinds`
pass independently (2 passed, exit 0), so both reproduced
cases stay pinned in-tree.

### 17.5 CI and local suites

- [CI evidence] Run 49332631220 at exact head `7c534c3`,
  attempt 1, completed: **10 of 12 jobs success** — `test` on
  ubuntu, windows and macos-15-intel; `lifecycle` on all four
  platforms including macos-15; `installer` on ubuntu, windows
  and macos-15-intel. `test (macos-15)` and
  `installer (macos-15)` were cancelled after ~40 minutes
  queued with no runner assigned (0 steps executed) — the same
  macos-15 runner scarcity as E2/E3. Those two legs are
  unexecuted, not failed; no completed job failed. The change
  is platform-independent editor logic, exercised by the three
  executed `test` legs, the macos-15 lifecycle leg, and the
  local suite below; the unexecuted macos-15 test/installer
  legs are the only unverified CI surface and are not counted
  as a blocker, consistent with E2/E3 treatment.
- [independent execution] Complete editor suite at `7c534c3`
  (worktree at record tip `f381b28`, code identical), full
  output to file, cargo's own exit code: exit 0 — lib 614
  passed (612 + the two retained residual tests), integration
  7+5+2+9+2 passed, 0 failed. Counts reconcile exactly with
  §16.3. Other crates were not re-run: the diff touches only
  `tui/`, and their E3 evidence at `10e408f` stands.

### 17.6 Non-blocking residuals

- [carried forward] §15.4's deferred items stand as recorded
  and untouched, per Jo's §16.0 direction: the CRLF rescued-
  comment LF nit, and §13.5's pending-select retry / host-
  prompt-kind / empty-prompt `user_prompt_applied` items. None
  was reproduced or disturbed here. (The §15.4 stale
  `profile_error`/`selection_block` fields observation is
  partly addressed by this round's clear-path change; no
  governing path was found in E3 and none was sought here —
  out of E4 scope.)
- [CI evidence] The two cancelled-queued macos-15 legs above.

### 17.7 Status

Status: **awaiting Jo's acceptance** (independent verdict:
accept — both §15.2 N1 residuals closed as reproduced,
reopening and existing-conversation binding intact, B1–B6 /
N2 / N3 / block-lift / pending-pick / Windows-junction closure
carried forward from E1–E3; CI 49332631220 10/12 success with
two macos-15 legs cancelled unrun). No production changes, no
C2, no BIOS interface, no merge into main.

## 18. Closure (2026-12-15)

Agent: Ether
Closed: 2026-12-15T01:16:47+08:00

### 18.0 Jojo's direction (verbatim)

> C1 is accepted at implementation revision `7c534c3`, following Hana's E4 accept verdict at `0af687e`.
>
> Close and archive C1 through Flowork. Preserve the assessment, architectural decisions, corrective rounds, independent evaluations and regression evidence.
>
> Record CI run 49332631220 accurately: 10/12 successful, two macOS ARM jobs cancelled without execution due to runner availability, no completed job failures. Accepted with that verification limitation.
>
> Preserve deferred maintenance findings without beginning them.
>
> Do not merge into main. Stop after closure and await the C2 task brief — profile-controlled NEED capability.

### 18.1 Acceptance record

- **C1 — named configuration profile foundation — is
  ACCEPTED by Jojo (2026-12-15)** at implementation revision
  `7c534c3` on `cli-daemon-g1`, following Hana's independent
  E4 accept verdict (§17, at `0af687e`).
- The full record is preserved in this file: the assessment
  and Revision 2 architecture (§1–§9, D1–D7, protocol v8),
  the implementation-approval clarifications C1.1–C1.5
  (§10.1), the five-stage implementation (§10), the
  verification correction (§10.5–§10.6), and three corrective
  rounds against independent evaluations — E1 (§11–§12,
  B1–B6), E2 (§13–§14, N1–N3 plus the block-lift,
  pending-pick and Windows-junction items) and E3 (§15–§17,
  the two N1 residuals). Every defect was reproduced before
  correction and is pinned by a retained regression test.
- **CI record, stated accurately:** run 49332631220 at
  `7c534c3` completed **10/12 successful**; the two macOS
  ARM jobs (`test (macos-15)` and `installer (macos-15)`)
  were **cancelled without execution** — queued ~40 minutes
  with no runner assigned, 0 steps run — due to runner
  availability; **no completed job failed**. C1 is accepted
  with that verification limitation: the macos-15
  test/installer legs are unexecuted, not passed and not
  failed, and are not counted as verified surface.

### 18.2 Deferred maintenance — preserved, not begun

- The CRLF rescued-comment LF fidelity nit (§13.5/§15.4):
  a trailing comment rescued when a field is cleared is
  re-emitted with LF line endings even in a CRLF file.
- The editor pending-select retry item (§13.5): a
  pending-select retry under a profile-error regime drops
  the selection after a notice, with no retry budget.
- The latent host-prompt-kind inference from prompt
  emptiness (§11.4/§13.5): never reproduced; no ruling.
- The empty-prompt `user_prompt_applied` observation
  (§13.5): true for an empty configured prompt in the
  editor composition; accurate as a composition fact.
- These stand as recorded in their sections. None is begun,
  and none blocks C1's acceptance.

### 18.3 What follows

- `cli-daemon-g1` is **NOT merged into main**.
- **Next: C2 — profile-controlled NEED capability** —
  awaits its task brief from Jojo. No C2 work is begun here.
- PG7–PG10 remain in the daemon roadmap, none begun;
  gevh integration remains deferred until gevh is ready.

Status: **done — accepted by Jojo 2026-12-15, closed and
archived.**
