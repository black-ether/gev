# A8d Recovery — W2 send-time freshness (the mandatory pre-release security requirement)

Baseline: `windows-w5-verify` @ `a851a83` (A8c + the
shared-target-dir follow-up). Checkpoint tip: see the
staging commit on `windows-w5-verify` /
`wip/a8d-checkpoint`.
A8e NOT begun — this checkpoint stops for Jojo's review +
Windows verification.

## What W2 was, and what closes it

W1 was closed by A7f.2 (reload-and-reconcile at panel
open). W2 was the remaining window (A7E-RECOVERY §1,
Jojo's classification: an **unresolved pre-release
security requirement**): a panel/session whose resolved
configuration was installed BEFORE another process
changed the configuration — removal of the in-use
provider, a removal block placed on it, a full endpoint
change, an auth-method or credential-reference change,
a model change — could still send under the stale
configuration. A8d closes that at **turn start in both
hosts**, plus **immediately before dispatch in the
CLI**. The rule now in force: **no host sends under a
configuration that another process has since changed
on any security-relevant field — the turn is refused
before dispatch, nothing is transmitted, and the fresh
values are never silently adopted for the refused
turn.**

One deliberate difference from the A8 plan's §8.2
sketch, per Jojo's A8d brief: §8.2 would have let
"non-security drift" (its example: a changed model)
re-install and proceed. The brief's semantics are
stricter and govern: **any** difference on the six
fields refuses the turn, the model included. The fresh
configuration is adopted, if at all, for the NEXT
turn through the host's ordinary re-resolution.

## The shared comparison (gev-ai)

`gev_ai::client::freshness_change(installed, fresh) ->
Option<FreshnessChange>` is the one comparison both
hosts use. It is field-scoped over exactly six fields,
in this order:

1. **Removal blocks** covering the selection (the
   fresh resolution's `selection_block` vs the
   installed one) → `ProviderBlocked`.
2. **Selected provider identity** → `ProviderChanged`.
3. **The full endpoint** — the whole `base_url`
   string, origin AND path (a path-only change on the
   same origin registers; the tests pin exactly that)
   → `EndpointChanged`.
4. **Auth method** → `AuthChanged`.
5. **Credential reference** — the stored credential
   identifier, and `api_key_env` (the reference an
   `env` provider's key is resolved through) →
   `CredentialChanged`.
6. **Model** → `ModelChanged`.

It is NOT a whole-config equality: the shared layers
(`system_prompt_extra`, `context_policy`) are not
compared, and a change to any OTHER provider cannot
register at all, because both inputs are
single-provider resolutions of the same selection —
the unrelated-provider case is pinned by tests in
both hosts (§Tests).

## Where each gate sits, and why

### The editor: the top of `ai_send`

`Model::ai_freshness_gate` runs at the top of
`ai_send` (`tui/src/app/ai_panel.rs`), before the
question is assembled and before `Session::send` is
called. That is the panel's true dispatch boundary:
**both** the first Enter and the cap-confirming second
Enter pass through `ai_send`, so the check sits after
the last user confirmation (the send preview / token
cap) and immediately before the request. The gate:

1. Takes the installed config from the session. An
   installed **blocked stand-in** passes the gate
   untouched — it has no endpoint, sends nothing by
   construction, and the engine's own
   `SelectedProviderRejected` refusal stands (this
   also covers the A7f.2 state-unreliable posture,
   whose only installed config is the stand-in). With
   no state attached there is no fresh slice to read
   (the reconcile's own boundary) and the gate passes.
2. Reads the AI slice through the **checked read**
   (the A7f.2 S3 reliability definition, shared with
   the CLI via `aistate::load_from_path_checked`'s
   panel twin `read_ai_slice_checked`). Unreliable →
   **fail closed**: the failure is recorded
   (`state_unreliable`), announced, the blocked
   stand-in is installed via `ai_apply_provider`, and
   the send refuses. No send under stale security
   state.
3. Loads `ai.toml` fresh (`ai::load_providers`),
   builds through the one assembly
   (`merged_with_state(&fresh)`), and resolves in the
   panel's own two-step shape (`resolve(pick, None)`,
   then `config_for` with the selected provider's
   remembered override from the fresh slice — the
   deliberate panel exception A7e named; the gate
   changes the panel's freshness, not its resolution
   semantics).
4. Compares. On any difference: a notice naming what
   changed (below), then the panel lands the fresh
   truth through `ai_reconcile_state_at_open` +
   `ai_reresolve` (the A7f.2 machinery, safeguards
   S1/S2/S3/S5 untouched), and the turn is refused.
   The next Enter sends under the current
   configuration. A freshness refusal is NOT an
   absent credential and never opens the key prompt.

### The CLI: immediately before dispatch

`verify_fresh_before_dispatch` (`cli/src/main.rs`)
runs inside `dispatch_after_prepare`, between
`prepare` and `run_turn` — after any interactive
setup completes and immediately before the session
is built and the turn dispatched. The A8b setup can
take minutes between `prepare`'s resolution and the
send (masked key entry, discovery, model pick); that
gap is precisely what this check covers, and the
saboteur test (§Tests) exercises it by re-pointing
the endpoint *during* key entry. The check reloads
the slice through gev-ai's public checked loader
(fail closed, same wording family as `prepare`'s own
checked load), reloads `ai.toml`, re-resolves through
`resolve_for_use`, and compares the same six fields.
On a difference it refuses with exit 1; the recovery
path is explicit in the message — re-run, since each
invocation resolves fresh anyway.

## Refusal wording, per change class

Editor (panel notice; the suffix is "…outside this
panel since its configuration was resolved. The panel
now shows the current configuration; press Enter to
send under it."):

- Blocked: `sending refused — nothing was sent: the
  selected provider "X" was removed or is now blocked`
- Identity: `the selected provider changed from "X"
  to "Y"`
- Endpoint: `the endpoint for "X" changed from <old>
  to <new>`
- Auth: `the authentication method for "X" changed`
- Credential: `the credential reference for "X"
  changed`
- Model: `the model for "X" changed from <old> to
  <new>`
- Unreliable state: `the state file could not be
  re-read reliably (<detail>) — this send was refused
  and nothing was sent: sending is blocked until the
  state file can be read, rather than sending under
  state that may be stale`

CLI (stderr, exit 1; the suffix is "…since this
invocation resolved its configuration — nothing was
sent. Run gev again to ask under the current
configuration."): the same six class wordings in
terminal form (`the selected provider 'X' was removed
or is now blocked`, etc.), and for an unreliable
state read the `prepare`-family fail-closed message.

## Residual windows — stated plainly, not papered over

Two windows remain, by construction, and are
**accepted residuals**, not oversights:

1. **The check-to-send race.** A change that lands
   between a host's freshness check and its request
   reaching the wire cannot be closed from the host
   side: there is no provider-side compare-and-send
   primitive to bind the check to the send. The gate
   shrinks W2 from "the whole time a panel stays open
   / a setup takes" to the milliseconds between the
   final check and dispatch.
2. **The mid-turn NEED redispatch window.** Later
   rounds of a multi-round turn reuse the
   turn-start-verified configuration (the engine owns
   redispatch, and a turn is one user intent already
   gated). A change landing mid-turn is caught at
   the NEXT turn's gate, not mid-turn. Making the
   engine re-resolve per fetch round would change
   `Session`'s snapshot semantics (an A5 decision)
   and was not smuggled into this checkpoint.

## Tests (19 new; the security cases are the checkpoint)

gev-ai lib (+1):

- `a8d_freshness_change_classifies_each_security_field`
  — each of the six fields classified by name from
  an installed config; the shared layers drifting is
  NOT a change; identical configs are not a change.

Editor, gev lib (+9), all over staged homes with the
blocking recording stub (every request body it
receives is captured, so "zero requests" is an
assertion over its record):

- `a8d_send_refuses_when_the_provider_was_removed_and_blocked`
  — B removes Alpha and records the block while the
  panel is open: Enter refuses, **zero requests**, and
  the installed config afterwards is the blocked
  stand-in (the post-removal truth, not re-armed).
- `a8d_send_refuses_when_the_selection_moved_to_another_provider`
- `a8d_send_refuses_when_the_endpoint_path_changed`
  (path-only, same origin)
- `a8d_send_refuses_when_the_auth_method_changed`
- `a8d_send_refuses_when_the_credential_reference_changed`
- `a8d_send_refuses_when_the_model_changed`
- `a8d_send_proceeds_when_only_an_unrelated_provider_changed`
  — Beta's model changes; Alpha's turn sends, exactly
  one request, answer rendered (field-scoped, not
  whole-file hashing).
- `a8d_send_proceeds_when_nothing_changed` — the
  gate-active positive path with state attached.
- `a8d_send_fails_closed_when_the_state_file_becomes_unreadable`
  — corrupt state at send: refused, failure recorded
  and announced, stand-in installed, zero requests.

CLI, gev-cli unit (+9), driven through the real
post-prepare path (`prepare` → mutate → the gate):

- `a8d_predispatch_refuses_a_provider_removed_and_blocked_after_prepare`
- `a8d_predispatch_refuses_an_endpoint_path_change_after_prepare`
- `a8d_predispatch_refuses_an_auth_method_change_after_prepare`
- `a8d_predispatch_refuses_a_credential_reference_change_after_prepare`
- `a8d_predispatch_refuses_a_model_change_after_prepare`
- `a8d_predispatch_refuses_a_selection_change_after_prepare`
- `a8d_predispatch_ignores_an_unrelated_providers_change`
  — verify passes and the dispatch sends (one chat
  request, the stub's answer returned).
- `a8d_predispatch_fails_closed_on_an_unreadable_state_file`
- `a8d_predispatch_refuses_a_change_made_during_interactive_setup`
  — the honest construction for the setup gap: a
  scripted prompt whose key-entry step rewrites
  `ai.toml`'s endpoint (another process acting
  *during* setup, after `prepare`'s resolution); the
  pre-dispatch check refuses and zero chat requests
  reach the stub.

Every refusal case asserts **zero requests** at the
stub. All pre-existing suites pass unchanged —
including the A7f.2 reconcile pins, the A6h security
cases, and the panel send pins (the gate is a no-op
pass for the in-memory hosts that attach no state,
which is the reconcile's own boundary).

## Counts (Linux, decomposed)

| Package | Baseline `a851a83` | A8d |
|---|---|---|
| root (rrg) | 259 | **259** |
| gev lib / bin / integration | 516 / 7 / 18 | **525 / 7 / 18** |
| gev-ai lib / integration | 278 / 21 | **279 / 21** |
| gev-cli unit / integration | 22 / 21 | **31 / 21** |
| **Grand total** | **1142** | **1161** |

Expected Windows grand total: **1158** (the
established −3 platform delta in gev-ai's lib,
unchanged). Goldens untouched (no golden file in the
diff; `tests/golden.rs` passes). Warning sets are the
baselines' (gev-ai's pre-existing `unused_mut`; gev
lib's pre-existing `ai_dropdown_lines` dead-code note
and the panel tests' pre-existing warnings — verified
present at the baseline).

## Measurements (reported as measured)

- gev release: **9,115,040 B** vs A8c's 9,110,936 B =
  **+4,104 B**.
- gev-editor release: **53,652,792 B** vs A8c's
  53,649,544 B = **+3,248 B**.
- AI PTY smoke: **67/67** against this tree's release
  gev-editor (the editor send path changed, so the
  run was required, not cited; log in
  `~/workspace/a8d-smoke/`).

## Jojo's manual verification (Windows)

The practical subset, against the staged tip:

1. Build both binaries (shared target dir:
   `target/release` holds `gev.exe` and
   `gev-editor.exe` side by side).
2. Editor, removal while open: open gev-editor on a
   file, open the AI panel (`a`). In a SECOND
   gev-editor (or by editing the files), remove the
   selected provider (or change its model/endpoint in
   `ai.toml`). Back in the first panel, press Enter:
   the send must refuse with a notice naming the
   change and **nothing is sent**; press Enter again
   and the panel sends under the new configuration
   (or stays blocked, for a removal).
3. CLI, the setup gap: in a scratch config home,
   start `gev "question"` for a provider with no
   stored key; while the key prompt waits, edit
   `ai.toml` in another window (change the model);
   finish setup — the ask must refuse, naming the
   model change, with nothing sent. Re-run `gev
   "question"` and it answers normally.
4. Sanity: with no second process touching anything,
   panel sends and CLI asks behave exactly as before.

## Preserved, explicitly

A7f.2 in full (reconcile at open, S1/S2/S3/S5 — the
gate composes with it: reconcile at open, verify at
send); the credential-prompt rules (only genuine
absence prompts; a freshness refusal never prompts);
the A6/A7 security pins; configuration and state
formats (nothing about any file changed); the CLI's
output contract (stdout remains Final-answer-only —
the gate speaks on stderr).
