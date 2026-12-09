# A8e Recovery — the minimal `gev model` surface (revised scope)

Baseline: `windows-w5-verify` @ `f074ed7` (A8d accepted).
Checkpoint tip: see the staging commit on
`windows-w5-verify` / `wip/a8e-checkpoint`.
A8f NOT begun — this checkpoint stops for Jojo's review +
Windows verification.

## The revision

A8e was originally specced (plan §5.2, §10) as the full
`gev config` surface: status/list, add/edit/remove,
selection, set/delete credentials, discovery + model
selection, and a connection test with an explicit
billable disclosure. Jojo rejected that design as too
complicated and approved a minimal replacement
explicitly: everything under `config` is just provider /
model configuration, so the command is named for what it
holds — **`gev model`** — and the surface is exactly
five forms. The plan carries the revision as a note in
§9 (with a pointer on the §10 A8e bullet); §5.2 stands
as the record of the original design.

Deliberately dropped, and pinned as absent by tests:

- **`edit`** — rm + add covers it; real editing lives in
  the editor.
- **`test`** — discovery at add time proves endpoint +
  key, and the first real question is the honest
  end-to-end test. (This also retires §5.4's billable-
  disclosure design unbuilt: there is no test command
  to disclose about.)
- **Standalone credential verbs** — setting a key rides
  `gev model key`; deleting one rides rm's
  credential-fate report (a removal never deletes a
  credential; the explicit deletion stays the editor's
  / management layer's operation).
- **`gev config` itself** — removed entirely, no alias.
  The route is a usage error (exit 2) whose stderr
  names the removal and points at `gev model`, so a
  stale script learns the new word instead of asking a
  one-word question by accident.

## The surface as built

All of it lives in `cli/src/main.rs` (the model
section); no other package changed. `gev model --help`
lists the five forms tersely; the main `--help` gained
the one line `gev model — provider and model settings`
(the help pin's line bound still holds at 12).

- **`gev model`** — read-only status on stdout:
  current provider, endpoint, effective model, and the
  authentication state in the resolver's own classes
  (stored → credential reference + resolution class;
  env → variable named, set or not; none → no key
  sent). A blocked selection reports as blocked
  (provider + reason) and exits 1 — the configuration
  cannot send as it stands. No configuration at all
  exits 1 with the no-config note.
- **`gev model list`** — the effective set (file
  definitions plus state fallbacks, through the one
  assembly), each with effective model and auth
  method, the current provider marked `*`. A blocked
  selection and parser-rejected entries are shown as
  `!` lines — neither silently vanishes.
- **`gev model use <name> [model]`** — explicit
  selection through `manage::select_provider` (the
  pick moves; a removal block on THAT name lifts in
  the same transaction, name-scoped — the A6 rule).
  The optional model rides the shared state
  transaction as a `SetAiModel` op — the same op the
  ask's model step persists through (the management
  layer keeps provider selection and model selection
  apart by design, and so does this verb). An unknown
  name is refused by name before anything is written.
- **`gev model add`** — interactive add (see below).
- **`gev model rm <name>`** — removal through
  `manage::remove_provider`, with the A6 disclosure
  reported whole (see below).
- **`gev model key <name>`** — set/replace a stored
  provider's key: masked entry, stored through the
  management layer's setup wrapper under the
  established consent rules (the A8b flow's
  `store_key_with_consent`, shared verbatim — origin
  binding, Withheld-first consent, the plaintext fact
  stated before the question). Env and keyless
  providers are refused in plain terms naming the
  variable / the absence — gev never converts a
  provider's auth method on its own. Non-TTY refuses
  before anything is read or written.

### What `add` reuses

`model add` is the A8b first-run custom flow's
components invoked on demand, not a second
implementation:

- the **Prompt seam** (line / masked secret /
  confirm) — the same seam the terminal and the
  scripted tests drive;
- **`manage::generate_credential_id`** for the stored
  provider's internal credential id;
- **`client::ensure_template_at`** when no `ai.toml`
  exists yet (the default provider and the [gevcard]
  policy home land first, exactly as first-run);
- **`manage::add_provider`** for the definition +
  selection (the editor's add semantics: an add
  selects);
- **`prompt_for_key` → `store_key_with_consent`** for
  the stored provider's key step;
- **`ensure_model`** for discovery → pick → manual
  fallback, persisting through the shared state
  transaction.

The one generalisation over first-run's custom path:
the auth question offers stored (Enter), `env`
(variable name asked next), or `none`. Cancellation
during the collection steps (name, endpoint, auth)
creates nothing — the definition is only written
once all three are in hand; cancelling later, at the
key prompt, leaves the provider configured but
unauthenticated, exactly the first-run outcome. A
duplicate name is refused up front in plain terms,
with the management layer's own duplicate refusal as
the backstop.

### What `rm` reports

The removal outcome is disclosed whole, in the
management layer's own facts: the home the definition
lived in; a cleared pick; the aftermath (name
vacated / a different definition promoted under the
name — endpoint named / the built-in default restored
/ no effective change); a recorded selection block,
when one was set; a malformed-state backup, when one
was made; and the **credential fate** — still
referenced (by whom; NOT deleted) or orphaned (named;
remains stored — a removal never deletes a
credential). The credential reference is captured
from the effective set before the removal, because
the outcome itself does not carry it.

## Invariants held

- Every mutation goes through the shared manage /
  statefile transactions — no direct ai.toml or
  state.toml editing anywhere in the CLI (the diff
  touches only `cli/`; gev-ai and the editor are
  byte-untouched).
- The other host's state fields and removal blocks
  are preserved by construction (the same machinery),
  and pinned: a state-fallback provider staged the
  editor's way survives CLI `use`/`rm` writes and
  stays listed (binary test).
- Security semantics inherited unchanged:
  rejected-selected blocks (status reports them;
  sends still refuse in the engine), the vacated-name
  block on removing the selected provider (disclosed
  by rm, shown by list, reported by status, lifted
  only by an explicit selection), origin binding and
  consent on key storage, distinct failure classes,
  and no secret value in any output.
- The model verbs that read security-relevant state
  use the checked slice load (the A7f.2 S3 discipline,
  via the new `checked_slice` helper): an unreliable
  state file fails closed with the refusal announced.
- Interactive verbs (add, key) refuse cleanly without
  a TTY and write nothing; read-only verbs (status,
  list) and the transactional verbs (use, rm) work
  non-interactively.

## Interoperability evidence

- **CLI → ask/editor:** `a8e_model_add_stored_provider_completes_and_answers`
  — a provider added through `model add` (key stored,
  discovery pick persisted) is then resolved through
  the editor-side surface (`resolve_for_use` over the
  checked slice — the A6h host shape) and answered by
  an ask over the same home, the chat carrying the
  stored key.
- **Editor → CLI:** `model_status_and_list_describe_an_editor_staged_home`
  (binary) — a home staged entirely through gev-ai's
  management layer (the editor's operations) is
  described by the real binary's status/list with no
  translation; `model_use_and_rm_work_without_a_terminal`
  extends it to writes, with the state-fallback
  preservation pin above.

## Tests (14 new, 1 re-based; all stub-backed under the blocking discipline)

In-process (unit, `cli/src/main.rs`; baseline 31 → 41):

- `a8e_model_add_stored_provider_completes_and_answers`
- `a8e_model_add_refuses_without_a_terminal_and_creates_nothing`
- `a8e_model_key_replaces_the_stored_key` (the next ask
  carries the rotated key)
- `a8e_model_key_refuses_env_providers_and_non_terminals`
- `a8e_model_use_switches_provider_and_sets_model`
- `a8e_model_use_lifts_a_removal_block` (A6f-3
  promotion staging: resolution-for-the-name is the
  blocked stand-in; `use` lifts; the lifted selection
  resolves to the promoted twin, knowingly)
- `a8e_model_rm_reports_an_orphaned_credential_without_deleting_it`
- `a8e_model_rm_reports_a_still_referenced_credential`
- `a8e_model_status_and_list_exit_codes`
- `a8e_model_status_reports_a_blocked_selection` (the
  A6g vacated-name shape: status 1 while blocked, list
  0, an explicit selection of the survivor restores
  status 0)

Binary (`cli/tests/cli_model.rs`, new; integration
21 → 25):

- `model_status_and_list_describe_an_editor_staged_home`
- `model_use_and_rm_work_without_a_terminal` (including
  the vacated-name block that removing the selected
  provider records, and the explicit-selection
  recovery)
- `model_add_and_key_refuse_without_a_terminal`
- `config_is_a_usage_error_and_the_dropped_verbs_do_not_exist`

Re-based, honestly: `config_and_unknown_flags_route_as_usage_errors`
→ `config_is_gone_and_model_shapes_route_as_usage_errors`
— the `config` assertion keeps its exit code (2) for a
new reason (the word is gone, not stubbed), and the pin
grows the model shape matrix (help 0; unknown/edit/test
verbs and malformed arities 2 — all decided before any
path is consulted). The terse-help pin gains the model
line and the no-`gev config` assertion. No config-status
pins existed to remove: at the baseline, `gev config`
was the A8e stub route, never a status read.

## Counts (Linux, decomposed)

| package | baseline @ f074ed7 | A8e |
|---|---|---|
| root (rrg) | 259 | 259 |
| gev (editor) | 525 + 7 + 18 = 550 | 550 |
| gev-ai | 279 + 21 = 300 | 300 |
| gev-cli | 31 + 21 = 52 | **41 + 25 = 66** |
| **grand total** | **1161** | **1175** |

Delta: +14, all in gev-cli (+10 unit, +4 integration).
Expected Windows: **1172** (the standing −3 platform
delta lives in gev-ai's lib, untouched). Goldens
untouched. PTY not re-run — no editor code changed
(the diff is `cli/src/main.rs` + `cli/tests/cli_model.rs`
only); the standing 67/67 from A8d holds. The one
warning in the build remains gev-ai's pre-existing
`unused_mut`.

## Measurements (reported as measured)

- gev release: **9,263,320 B** (A8d: 9,115,040 B;
  +148,280 B for the model surface — presentation over
  the already-linked manage machinery).

## Jojo's manual verification (Windows)

Short subset, from `target\release` (both binaries are
already siblings there):

1. `gev model` and `gev model list` against your real
   home — the current provider/endpoint/model/auth
   state should match what the editor shows.
2. Add a Custom provider: `gev model add` — name, the
   endpoint, Enter for a stored key, type the key,
   pick the discovered model. Then ask it something:
   `gev "what is the capital of France?"` — the answer
   should come from the new provider (stderr names it).
3. `gev model use <another provider>` and ask again —
   the ask switches; `gev model use <name> <model>`
   also remembers a different model for it.
4. Rotate a key: `gev model key <name>`, type the new
   key; the next ask uses it.
5. Remove one you no longer need: `gev model rm <name>`
   — read the credential-fate line (still referenced,
   or orphaned-but-stored). If you remove the
   *selected* provider and nothing stands under its
   name, note the recorded block: `gev model` reports
   blocked until you `gev model use` another provider.
6. `gev config` — a usage error pointing at `gev model`.

## Preserved, explicitly

- Editor behaviour and goldens: untouched (no `tui/`,
  `ai/`, or root file changed).
- The A6/A7 security semantics — rejected-selected
  blocks, removal blocks and their name-scoped lift,
  origin binding, consent-gated plaintext storage,
  still-referenced credential protection — are
  inherited through the shared machinery, not
  re-implemented; the new pins exercise them through
  the CLI verbs rather than restating them.
  (Secret-absence is asserted where the tests stage
  one: the status/list binary test checks both
  streams, and the add/key in-process tests check
  the dialogue's notes.)
- W2's gates (A8d) are untouched: the model verbs
  never send, and the ask path's freshness checks are
  exactly as staged at `f074ed7`.

---

# A8e follow-up — Jojo's hands-on corrections (NOT yet accepted; A8e @ `265aa03` was not accepted — this follow-up lands on the same line)

Jojo's feedback on the staged surface, in substance:

1. The verb flow is not intuitive like the editor's
   setup — "the command after model is invisible,
   users won't know what to type."
2. In `model add`, the API key should come before
   the auth type.
3. The masked key entry shows NOTHING when a key is
   pasted — "not even a blink cursor."
4. `gev model` itself should be an interactive
   picker like the editor's, but simpler.

And his amendment to (2), superseding it: **remove
the auth-type choice from the CLI add flow
entirely.** The CLI never asks auth type.

## A. The interactive `gev model` picker

Bare `gev model` on a real terminal now opens a
single-screen picker (stderr, like every CLI
dialogue; stdout stays clean). Non-TTY `gev model`
keeps the plain status output, and ALL verbs
(list/use/add/rm/key) are unchanged — the picker is
the human front door, the verbs remain the
scriptable forms. The gate is a new `Prompt`
method, `is_terminal` (default false; only the real
`TerminalPrompt` answers true), so a scripted seam
can never open it.

- Rows are the `model list` assembly
  (`merged_with_state` over the checked slice —
  fail closed as every model verb): name, endpoint,
  effective model, auth; the current provider is
  marked `*`, a blocked selection `!` (a block whose
  name no longer stands in the list is reported as
  the picker's opening message instead — it has no
  row to mark).
- Keys: ↑/↓ (and j/k) navigate — the stated rule is
  CLAMP at both ends, no wrap; the selection starts
  on the current provider. **Enter** runs discovery
  against the highlighted provider and opens its
  model list (same interaction shape, plus a
  "type a model name instead…" row); Enter there
  selects provider + model through the same
  transactions as `use`. Esc backs out. Discovery
  failure is reported in the message line and
  returns to the provider list with nothing changed;
  an empty discovery falls back to manual entry, as
  in the A8b flow. **`d`** removes the highlighted
  provider — inline y/n confirmation first — through
  `manage::remove_provider`, with the full A6
  disclosure (incl. credential fate) printed by the
  suspended `model rm` run. **`r`** replaces the
  highlighted provider's key (the `model key` flow;
  env/keyless refusals are that flow's own, printed
  verbatim). **`a`** adds a provider (the `model add`
  flow below). **`/`** filters: typing narrows by
  case-insensitive substring over name/endpoint/
  model; while filtering, letters type instead of
  triggering actions; Enter/Esc leave filter mode
  keeping the filter; Esc in Browse (or `q`, or
  Ctrl-C) quits.
- Implementation shape: a pure state machine
  (`ModelPicker`: rows + `PickerKey` in,
  `PickerEffect`s out; discovery results fed back
  through `on_models`) with a thin crossterm runner.
  Mutations run by suspending raw mode and calling
  the existing verb functions with a fresh
  `TerminalPrompt`, so their notes/disclosure print
  as ordinary lines and stay in scrollback; rows are
  then reloaded. crossterm was already gev-cli's
  dependency (masked entry) — **no new dependency,
  no ratatui** (the manifest comment now says so).

## B. The add flow: key first, no auth question (the amendment)

`model add` (and the picker's `a`, which is the same
flow) is now: **name → endpoint → API key (masked)
→ discovery → model pick → save.** The
stored/env/none question is GONE. A provider added
from the CLI is Stored auth — the A6g ordinary
default — with a generated credential id, and the
already-asked key lands through
`store_key_with_consent`, inside which the gevcard
policy and plaintext-consent rules apply exactly as
before (the consent question that is part of the
storage policy remains; what was removed is the
auth-METHOD selection). Cancelling or emptying the
key prompt behaves as the ask route's
provider-driven prompt always has (cancel: nothing
is created; empty: the provider stands configured
but unauthenticated). Env/none providers remain
creatable/editable in gev-editor and via ai.toml,
and every existing CLI behaviour toward them
(list/use, the `key` refusals, status classes) is
unchanged.

First-run alignment: the A8b first-run flow never
had an auth-type question — its custom path was
always Stored-only — so no code changed there; a
new pin (below) records the fact over its recorded
prompt sequence, so the CLI-wide rule "never asks
auth type" is tested on both flows.

## C. Masked-entry feedback: root cause and fix

Root cause, as found in the old `read_secret_key`:
the loop matched only `Event::Key` and echoed
NOTHING — no mask glyph, no cursor movement — so
typed input produced zero visual feedback, and a
paste the terminal delivered as a single
`Event::Paste` was silently discarded by the
catch-all `continue`; bracketed paste was never
enabled. A pasted key therefore looked exactly like
a dead prompt — "not even a blink cursor" is the
accurate description of what the code did.

The fix is one shared component, `SecretEntry`
(every CLI key prompt uses it — add, key, first-run,
the ask-time credential prompt): fed events
accumulate the value (control characters are
refused entry — a credential cannot hold them);
what is RENDERED is one `•` per character, redrawn
at the entry position after every event, with the
cursor explicitly shown sitting after the last
glyph. Bracketed paste is enabled around the read
and `Event::Paste` feeds the whole string at once
(the mask grows by the pasted length in one step);
a paste arriving as ordinary key events registers
char by char. Backspace removes one glyph. The key
VALUE never appears on screen — the render is
glyphs only, pinned by test.

## Tests (13 new, 1 adjusted; the rest of A8e untouched)

New in `cli/src/main.rs`'s unit suite (41 → 54):

- Masked entry (3): typed characters + backspace
  count and assemble exactly; a paste counts as one
  event (mask grows by the pasted length) and its
  control characters are dropped; the mask is
  glyphs only — its length is the value's length
  and the value never appears in it; Cancel
  discards.
- Picker state machine (8): navigation clamps at
  both ends and starts on the current provider;
  filter narrows and letters TYPE in filter mode
  ('d' filters, removes nothing); matching is
  case-insensitive over name/endpoint/model and Esc
  leaves filter mode keeping the filter (Esc in
  Browse is the quit); `d` asks for confirmation
  before any removal effect exists (n backs out,
  only y emits it); Enter emits discovery, a model
  pick emits select-provider-and-model; the model
  list's manual row is reachable and Esc backs out
  changing nothing; discovery failure reports
  distinctly with no effect, empty discovery falls
  back to manual entry; `r`/`a`/`q`/Ctrl-C emit
  their effects.
- Flow shape (2): the recorded prompt sequence of
  `model add` contains a key prompt, NO auth-type
  question and no env question anywhere, and the
  key precedes the model pick — and the created
  provider is Stored with a generated credential
  id; the same no-auth-question pin over the
  first-run custom flow's recorded sequence.
  (The seam now records every call —
  `line:<label>` / `secret:<label>` /
  `confirm:<label>` — in `ScriptedPrompt::calls`.)

Adjusted (1): `a8e_model_add_stored_provider_completes_and_answers`
— the scripted auth answer (`""` for stored) is
removed from its script and its comment updated;
the flow it drives is otherwise the same. No other
pin changed: the verbs, the routing pins and the
binary suites are exactly as staged at `265aa03`.

PTY verification (this VM, real terminal, local
blocking stub): the picker listed both staged
providers with the current one marked; ↓ + Enter
ran discovery and showed the model list; picking
`stub/beta-2` persisted provider + model to
state.toml and announced the selection; `/alp`
narrowed to one row; Esc then `q` exited 0. A
bracketed paste of a 17-character key into
`gev model key` grew the mask by exactly 17 glyphs
with the value never echoed; consent given, the
key landed in gevcard.toml and the command exited
0. (One staging note: the store's directory
posture rule refused the first hand-made home
whose config directory lacked the controlled
descriptor — chmod 0o755, the fixture descriptor
the test harness applies, resolved it; that is
the A6 rule working, not a defect found.)

## Counts (Linux, decomposed)

| package | A8e @ 265aa03 | A8e follow-up |
|---|---|---|
| root (rrg) | 259 | 259 |
| gev (editor) | 550 | 550 |
| gev-ai | 300 | 300 |
| gev-cli | 41 + 25 = 66 | **54 + 25 = 79** |
| **grand total** | **1175** | **1188** |

Delta: +13, all gev-cli unit tests. Expected
Windows: **1185** (the standing −3 delta is in
gev-ai's lib, untouched). Goldens untouched. The
diff is `cli/src/main.rs` + `cli/Cargo.toml`
(comment only) + this doc — no `tui/`, `ai/` or
root file changed, so the editor PTY baseline
(67/67, A8d) stands; the interactive surface this
follow-up adds was PTY-verified directly (above).
The build's only warning remains gev-ai's
pre-existing `unused_mut`.

## Measurements (reported as measured)

- gev release: **9,316,544 B** (A8e: 9,263,320 B;
  +53,224 B — the picker, the entry component and
  their tests' share of the binary).

## Jojo's manual verification (Windows)

From `target\release`, with your real configuration:

1. `gev model` — the picker opens on your
   providers, current one marked. ↑/↓ moves; the
   highlight clamps at the ends.
2. `/` and type part of a name — the list narrows
   as you type; Enter keeps the filter; Esc (in
   Browse) or `q` quits.
3. Enter on a provider — its models load; Enter on
   a model selects it (status afterwards agrees);
   Esc backs out without changing anything. Try
   Enter on a provider whose endpoint is down: the
   failure is reported and nothing changes.
4. `d` on a provider you can spare — confirm with
   `y` and read the disclosure, including the
   credential-fate line; `n` (or Esc) cancels.
5. `r` on a stored provider — paste a key with
   Ctrl+V: the mask grows by the pasted length and
   the cursor sits at its end; the key itself never
   shows. Enter, consent if asked, and the next ask
   uses the new key.
6. `a` — add a provider: name, endpoint, then the
   KEY (no auth question follows), then the model
   pick. Paste the key here too — same mask.
7. `gev model key <name>` in a normal shell —
   paste there as well; all key prompts share the
   fixed entry.
8. Piped sanity: `gev model | more` still prints
   the plain status (the picker is terminal-only).

---

# GROQ-USAGE-FIX — the OpenRouter `usage` ask no longer goes to every provider (2026-12-08)

A gev-ai client fix riding the A8e staging line for
Jojo's next verification pass; it does not reopen
A8e. Source: Hana's repro, relayed by Jojo.

## The bug

Adding Groq as a Custom provider
(`https://api.groq.com/openai/v1`, Stored auth,
model `openai/gpt-oss-20b`): key storage, model
list and model pick all worked, but chat failed —
HTTP 400, "property 'usage' is unsupported".
`build_request_body()` in `ai/src/client.rs`
unconditionally sent `"usage": {"include": true}`.
That field is OpenRouter's usage-accounting
extension, not a standard OpenAI property, and
strict providers reject unknown top-level
properties. The standard
`"stream_options": {"include_usage": true}` ask
is unrelated and stays for every provider.

## Branch taken: the FALLBACK (host gate), and why

Hana's preferred fix was dropping the field
entirely, conditional on first verifying live
against OpenRouter that cost/usage still returns
without it (their docs now say usage is returned
automatically). That live check **could not be
performed from this VM**: the only OpenRouter
route in the VM's gev config home names
`api_key_env = "OPENROUTER_API_KEY"`, and that
variable is not set in the VM's environment; no
gevcard credential store exists on the VM either.
Jojo's working credentials live on his Windows
machine and were not used. With the check
unperformed, the fallback governs:

- New shared predicate
  `usage_include_applies(base_url)` in
  `ai/src/client.rs`: true iff the endpoint's
  host — parsed by the existing shared
  `endpoint_origin` (lowercased host, port/case
  normalised), never string-matched — is exactly
  `openrouter.ai`.
- `build_request_body` adds the `usage` field
  only when the predicate holds. Every other
  provider's body is byte-for-byte what it was,
  minus the field.
- The predicate's doc comment records the
  pending live check: if a future live OpenRouter
  request confirms cost returns with the field
  dropped, the gate and the field can both go.

## The log descriptors follow the wire

Both hosts' research-log `session_start` records
hard-coded the same `request_params` summary with
the `usage` ask named unconditionally. They now
build that summary through the same predicate
(editor: `tui/src/app/ai_panel.rs` via the
`tui/src/ai.rs` re-export; CLI:
`cli/src/main.rs`), so the record names the ask
only when it will actually be sent. The recorded
request body itself was already the builder's
exact bytes and needed no change.

## Tests (3 new, all in gev-ai's lib)

- `request_body_omits_usage_for_non_openrouter_hosts`
  — builder pin: Groq's URL, a lookalike host
  (`openrouter.ai.example.com`), loopback, and an
  unparseable URL all produce no top-level
  `usage`; `stream_options.include_usage` still
  true in each.
- `request_body_includes_usage_for_openrouter_hosts`
  — builder pin: the canonical URL, a
  mixed-case host, and an explicit `:443` port
  all carry `"usage": {"include": true}`.
- `test_connection_chat_step_sends_no_usage_off_openrouter`
  — wire pin through `test_connection` itself
  (its chat step spawns the real request over the
  same builder) against the blocking recording
  stub: the body the stub receives parses as
  JSON with no `usage` field. This is also the
  `test_connection` coverage: there is one
  builder, and this test exercises its path end
  to end.

## Counts (Linux, decomposed)

| package | A8e follow-up @ 13b71d8 | GROQ-USAGE-FIX |
|---|---|---|
| root (rrg) | 259 | 259 |
| gev (editor) | 550 | 550 |
| gev-ai | 300 | **303** (lib 279 → 282; integration 21) |
| gev-cli | 79 | 79 |
| **grand total** | **1188** | **1191** |

Delta: +3, the new gev-ai pins. Expected Windows:
**1188** (the standing −3 delta is in gev-ai's
lib; the three new pins are platform-independent).
Goldens untouched. Editor code changed (the log
descriptor only), so the PTY smoke was re-run
against this tree's release gev-editor:
**67/67** (log in `~/workspace/groq-usage-fix-smoke/`).

## Measurements (reported as measured)

- gev release: **9,321,224 B** (A8e follow-up:
  9,316,544 B; +4,680 B measured).
- gev-editor release: 53,656,568 B.

## Jojo's manual verification (Windows)

1. The original repro, now expected to pass:
   Groq as a Custom provider
   (`https://api.groq.com/openai/v1`, Stored,
   `openai/gpt-oss-20b`), ask anything — chat
   answers instead of the 400.
2. OpenRouter still answers as before, and the
   panel's usage line still shows cost when the
   provider reports it (the gate keeps the ask
   for openrouter.ai, so no behaviour change is
   expected there — this is the observation that
   would, over time, support dropping the field
   entirely).

## Resolution (2026-12-08): the gate is retired, the field is dropped

The live check the fallback was waiting for has
been run — by Jojo, on Windows, through his proxy,
model `nvidia/nemotron-3.5-lightning:free`: a
streaming request **without** the top-level
`"usage": {"include": true}` field returned a
final usage chunk carrying
`prompt_tokens`/`completion_tokens`/`total_tokens`
**and** `"cost":0` with full `cost_details` (the
cost is 0 because the model is free; the
accounting structure is present without the ask).
OpenRouter returns usage and cost automatically,
exactly as its docs say.

Per Hana's original preferred fix, therefore:

- `build_request_body` never sends the top-level
  `usage` field, for any provider.
  `stream_options.include_usage` still goes to
  everyone.
- The `usage_include_applies` predicate and the
  `openrouter.ai` host gate are deleted
  (`ai/src/client.rs`), along with the editor's
  re-export of it (`tui/src/ai.rs`).
- Both hosts' `session_start` `request_params`
  summaries no longer build through the predicate:
  they name only the standard asks that every
  request actually carries, so the log never
  claims a usage ask that no request sends.
- Tests: the OpenRouter builder pin is flipped
  and renamed —
  `request_body_includes_usage_for_openrouter_hosts`
  → `request_body_omits_usage_for_openrouter_hosts_too`
  — asserting the field is absent for
  openrouter.ai (canonical, mixed-case host,
  explicit `:443`) with the standard ask intact.
  The non-OpenRouter pin and the
  `test_connection` wire pin stand unchanged.
  Net test delta: **0** (one rename, no adds or
  removals). Counts at the A8g follow-up tip:
  root 259, gev-editor 551, gev-ai 307, gev-cli
  114 — grand total **1231** Linux, expected
  Windows **1228** (the standing −3 in gev-ai's
  lib). Editor production code changed (the log
  descriptor), so the PTY smoke was re-run:
  **67/67** (log in
  `~/workspace/a8g-usage-gate-smoke/`).

# A8e follow-up 2 — the picker's model page: type-to-filter, no manual row (2026-12-08)

Jojo, on the model selection page (Enter on a
provider → discovery → the model list): "is
there a way to filter out the model by just
typing letters when enter the model selecting
page? … and remove the type a model name
option, there's no point for that, everything
is listed." Both changes are picker-only
(`cli/`); the editor and gev-ai are untouched,
and the manual-entry fallback in the first-run
setup flow and in `model add`'s `ensure_model`
path is NOT touched — those are separate code
(the picker's list is its own state machine;
nothing is shared with `ensure_model`).

## 1. Type-to-filter on the model page

The `PickModel` mode now carries a `filter`
string. The model page has no letter-key
actions, so there is no `/` mode switch:
printable characters type directly into the
filter (j and k are letters here, exactly as
in the provider page's filter mode; ↑/↓ are
the navigation keys). Matching is the provider
page's rule — case-insensitive substring over
the model ids (`visible_model_indices`).

- The selection is an index into the VISIBLE
  list and follows the provider page's clamp
  rule: after any filter change it clamps into
  the visible range (`clamp_model_selection`),
  so narrowing past the highlight lands it on
  the last visible row, never past the list.
- Backspace deletes the last filter character
  (the list widens again).
- Esc is two-stage: with a filter present it
  clears the filter and stays on the page; with
  the filter already empty it backs out to the
  provider list, as before.
- Enter picks the highlighted VISIBLE model;
  with no visible match it picks nothing and
  the page stays open.
- The page renders only the visible models;
  a non-empty filter shows as
  `filter: <text> (n of m)` under the list, and
  an empty match renders
  `(no models match the filter)`. The footer
  reads "type to filter · ↑/↓ move · Enter
  select · Esc clear, then back".

## 2. The manual-entry row is removed

- The `✎ type a model name instead…` row is
  gone from the model page, and with it the
  `PickerEffect::ManualModel` variant and its
  runner arm — the effect had no other user.
  Down now clamps on the last model.
- An EMPTY discovery result now reports
  exactly like a failure: the message line
  reads "gev: discovery returned no models for
  <name> — nothing was changed." and the
  picker returns to the provider list with no
  effect emitted. (Before, the empty case
  emitted `ManualModel` and dropped into the
  typed-name prompt.)

## Tests (4 new, 2 changed; all in gev-cli's unit suite)

New:

- `picker_model_page_typing_narrows_and_backspace_widens`
  — case-insensitive narrowing to one id, the
  rendered `filter: … (1 of 4)` line, Backspace
  widening.
- `picker_model_page_highlight_clamps_when_the_filter_narrows_past_it`
  — highlight on the last of five, filter
  narrows to two, highlight clamps to the last
  visible row; Enter then picks that narrowed
  highlight.
- `picker_model_page_esc_clears_the_filter_before_backing_out`
  — first Esc clears and stays, second Esc
  returns to Browse.
- `picker_model_page_enter_on_an_empty_filter_match_picks_nothing`
  — no effect, page stays, the empty-match line
  renders.

Changed pins, named:

- `picker_model_list_esc_backs_out_and_the_manual_row_is_reachable`
  → renamed
  `picker_model_list_has_no_manual_row_and_esc_backs_out`:
  the rendered page names no manual option,
  Down clamps on the last model, and Enter
  there picks it.
- `picker_discovery_failure_reports_and_changes_nothing`
  — its empty-discovery tail now asserts the
  failure-shaped report (no effects, Browse,
  "nothing was changed") instead of the
  `ManualModel` effect.
- `picker_enter_discovers_and_a_pick_selects_provider_and_model`
  — the `PickModel` mode equality gains the
  `filter` field (empty at open); behaviour
  unchanged.

## Counts (Linux, decomposed)

| package | GROQ-USAGE-FIX @ c2bce79 | A8e follow-up 2 |
|---|---|---|
| root (rrg) | 259 | 259 |
| gev (editor) | 550 | 550 |
| gev-ai | 303 | 303 |
| gev-cli | 79 | **83** (unit 54 → 58; integration 25) |
| **grand total** | **1191** | **1195** |

Delta: +4, the new model-page pins. Expected
Windows: **1192** (the standing −3 delta is in
gev-ai's lib, untouched). Goldens untouched.
Editor code did not change, so the PTY smoke
was not re-run; the GROQ-USAGE-FIX 67/67
stands.

## Measurements (reported as measured)

- gev release: **9,322,664 B** (GROQ-USAGE-FIX:
  9,321,224 B; +1,440 B measured).

## Jojo's manual verification (Windows)

1. `gev model`, Enter on a provider with many
   models (Groq or OpenRouter): the model page
   opens — just start typing (e.g. `oss`) and
   the list narrows as you type, with the
   `filter:` line counting the matches.
   Backspace widens it; ↑/↓ move within the
   narrowed list; Enter picks the highlighted
   model.
2. Esc once: the filter clears and the full
   list returns. Esc again: back to the
   provider list.
3. The `✎ type a model name instead…` row no
   longer appears at the bottom of the list.

# A8e follow-up 3 — reported model capabilities in BOTH hosts' model lists; the endpoint leaves the CLI's model displays (2026-12-08)

Jojo asked whether a model's context window,
vision and tool-use capacity are detectable
from the model list, then approved: "show
capabilities in the model picker when the
provider reports them". Two amendments landed
while the work ran:

- **Amendment 1 (Jojo):** the display must
  work in BOTH hosts — the editor's model
  dropdown is in scope, not a later pass. The
  PTY smoke was therefore re-run (below).
- **Amendment 2 (Jojo):** the provider endpoint
  URL comes out of the CLI's model-management
  displays — "it's messy". Section 4 below.

## 1. The capability record (gev-ai)

`ModelInfo` gains two fields beside the
existing `context_length`, all three OPTIONAL
and read per-field tolerantly in
`parse_models` — a misshapen field yields
`None` for that field and never costs the
model its row:

- `context_length: Option<u64>` — the first
  USABLE number wins: OpenRouter's
  `context_length`, then Groq's
  `context_window` (new: the Groq key is now
  read into the same field).
- `vision: Option<bool>` — OpenRouter's
  `architecture.input_modalities`: `Some(true)`
  when `image` is among the inputs,
  `Some(false)` when modalities are reported
  without it, `None` when absent or misshapen.
- `tools: Option<bool>` — OpenRouter's
  `supported_parameters`, the same shape with
  `tools` as the needle.

The bare OpenAI shape reports none of them
(all `None`). Nothing is ever inferred from a
model id and there are no hard-coded model
tables. All existing discovery consumers keep
working unchanged — the fields are additive
(`ModelInfo` also gains `Eq`, which the CLI's
picker mode already required of its contents).

## 2. One shared format (gev-ai)

`ModelInfo::capability_annotation()` builds
the row suffix — `128k ctx · vision · tools` —
or returns `None` when nothing displayable
was reported. Only POSITIVE reports render: a
`Some(false)` is a known absence, shown by
omitting the word, exactly like an unreported
one. The context format is the editor's
established rule, moved into gev-ai as
`format_context_length` (`262k ctx`, `1M ctx`,
`128 ctx` — exact millions collapse to `M`,
≥1000 collapses to whole `k` by integer
division, smaller prints raw) so the two
hosts share one implementation and cannot
drift; the editor's private `fmt_ctx` is
deleted.

## 3. Both hosts render it

- **CLI picker model page:** the page now
  carries `ModelInfo` end to end (discovery no
  longer strips to ids). A row with an
  annotation renders `> <id> · 128k ctx ·
  vision · tools`; a row with none renders
  byte-identically to before — no placeholder,
  no "unknown". The filter keeps matching ids
  ONLY: annotation text is display-only, never
  filter input (pinned — typing `vision` does
  not match a vision-capable model whose id
  lacks the word).
- **Editor model dropdown (Ctrl+P → Tab):**
  the `DropItem::Model` row appends the same
  annotation after the id, before the existing
  `· FREE` tag — so a row with context only
  renders exactly as it did yesterday
  (` <id> · 262k ctx`), and a bare row is
  unchanged. Filter/selection behaviour there
  is untouched.

## 4. Amendment 2: the endpoint leaves the CLI's model displays

- `gev model` status: the `endpoint:` line is
  gone (provider, model, auth state remain).
- `gev model list` rows: `  * Name — model M —
  auth stored` (the `— <url>` segment is gone).
- The picker's provider rows: `> * Name —
  model M — auth stored`; `ProviderRow` no
  longer carries `base_url` at all.
- The picker's provider filter matches name
  and model ONLY — the endpoint is not filter
  input, so nothing matches on invisible text.

Scope kept, per the amendment: error and
consequence wording elsewhere is NOT touched
in this pass — the A8d freshness refusal still
names an endpoint change, and the `model rm`
aftermath disclosure still names a promoted
definition's endpoint (it is a consequence
report about where sends would go, not one of
the three named displays). Flagged for Jojo
separately, not silently extended.

## Tests (7 new, 2 re-based, plus mechanical conversions)

New:

- gev-ai `parse_models_reads_reported_capabilities_per_provider_shape`
  — OpenRouter full record (all three fields,
  plus the reported-without shapes as
  `Some(false)`), Groq-shaped (context only),
  bare OpenAI-shaped (all `None`), and the
  both-keys precedence (`context_length` wins).
- gev-ai `parse_models_tolerates_malformed_capability_fields`
  — every field misshapen: both models keep
  their rows, fields stay `None`; an unusable
  `context_length` falls through to a usable
  `context_window`.
- gev-ai `capability_annotation_renders_only_what_was_reported`
  — the full string, the context format's
  three shapes, and known absences rendering
  as no annotation.
- gev-cli `picker_model_page_renders_reported_capabilities_and_bare_rows_unchanged`
  — the annotated row exact, the bare row
  byte-identical.
- gev-cli `picker_model_filter_matches_ids_not_capability_text`
  — the ids-only filter pin (section 3).
- gev-cli `picker_provider_rows_do_not_show_the_endpoint`
  — name/model/auth present, no endpoint text
  anywhere on the provider page.
- gev (editor) `dropdown_model_rows_show_reported_capabilities_and_bare_rows_unchanged`
  — the dropdown row carries the same
  annotation string; the bare row is exactly
  ` vendor/plain`.

Re-based, named:

- gev-cli `picker_filter_matching_is_case_insensitive_over_name_endpoint_and_model`
  → renamed `picker_filter_matching_is_case_insensitive_over_name_and_model`,
  and extended: endpoint text (`EXAMPLE`, in
  every staged row's old endpoint) now matches
  nothing.
- gev-cli (integration, `cli_model.rs`)
  `model_status_and_list_describe_an_editor_staged_home`
  — the status assertion "names the endpoint"
  is inverted: status and list now assert the
  endpoints do NOT appear.

Mechanical conversions (no behaviour change):
the CLI picker tests build models through a
`bare_model` helper now that the page carries
`ModelInfo`; the six `ModelInfo` literals in
the editor's tests gain `vision: None,
tools: None`.

## Counts (Linux, decomposed)

| package | A8e follow-up 2 @ d85e7f4 | A8e follow-up 3 |
|---|---|---|
| root (rrg) | 259 | 259 |
| gev (editor) | 550 | **551** (lib 525 → 526) |
| gev-ai | 303 | **306** (lib 282 → 285) |
| gev-cli | 83 | **86** (unit 58 → 61; integration 25) |
| **grand total** | **1195** | **1202** |

Delta: +7, the new pins above. Expected
Windows: **1199** (the standing −3 delta is in
gev-ai's lib; the new gev-ai pins are
platform-independent). Goldens untouched
(editor golden suite 2/2 inside the 551). One
honest note: a single run of gev-cli's
`lite_ask_works_with_no_companion_anywhere`
failed once mid-work in this sandbox and has
not reproduced since (the A8c record notes
the same transient spawn flake); no code was
changed in response.

## Measurements (reported as measured)

- gev release: **9,330,680 B** (follow-up 2:
  9,322,664 B; +8,016 B measured).
- gev-editor release: **53,656,880 B**
  (GROQ-USAGE-FIX build: 53,652,792 B;
  +4,088 B measured).

## PTY smoke

Re-run against this tree's release gev-editor
(editor code changed — amendment 1):
**67/67 checks passed** (log in
`~/workspace/a8e-fu3-smoke/`).

## Jojo's manual verification (Windows)

1. `gev model`, Enter on your OpenRouter
   provider: the model page annotates rows —
   `· 128k ctx · vision · tools` in whatever
   combination each model reports. Enter on
   DeepSeek: no annotations on any row, by
   design (its list reports nothing).
2. In the editor: open a file, Ctrl+P, Tab to
   the model list — the same annotations on
   the same models, in the same format.
3. `gev model`, `gev model list`, and the
   picker's provider page: no endpoint URL
   anywhere; typing endpoint text into the
   picker filter matches nothing.
