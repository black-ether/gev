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
