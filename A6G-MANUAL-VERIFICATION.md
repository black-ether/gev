# A6g Manual Verification — the AI panel on the shared management engine

A walk through the actual editor, for Jojo's Windows acceptance run.
Every step names the keys to press and the visible outcome to expect
(the panel's own labels and notice texts, as they are in the code).
Run it in the `windows-w5-verify` checkout once the A6g checkpoint is
staged there: `cargo run -p gev -- <some source file>` (or the built
`gev.exe`) on any file you like.

Conventions: "the chip" is the panel title (`ask · <provider> ·
<model>`). Notices are the muted lines the panel adds to its own
transcript. Config files live in `%USERPROFILE%\.config\gev\`
(`ai.toml`, `state.toml`, `gevcard.toml`).

## 0. Setup

- Start gev on a source file. Press `a`.
- **Expect:** the ask panel opens. The chip names the active provider
  and model. If the configured provider wants a key it doesn't have,
  a notice inside the panel says so (`AI isn't set up for …`) — the
  panel still opens.

## 1. Provider creation (add)

1. Press `Ctrl+P`. **Expect:** the switcher dropdown opens; its
   header reads `providers · models for <name> · ^E edit · Del
   remove · ^T test · ^K key`, followed by `provider: <name>
   (active)` rows and a `+ add provider…` row.
2. Arrow down to `+ add provider…`, press `Enter`. **Expect:** the
   `add provider` form (fields: Name, Base URL, API key env, Model).
3. Fill in a real provider you can test with, e.g. Name `Manual`,
   Base URL your endpoint, API key env the NAME of an env var you
   have set (or leave empty for a keyless local server), Model empty.
   Press `Enter` on the Model field to confirm.
   **Expect:** a notice `provider Manual added (saved to ai.toml)`
   (or `(stored in state.toml — ai.toml could not be appended to
   safely)` if your ai.toml can't be appended to). The dropdown
   reopens on the new provider and its model list loads; the chip
   switches to it.
4. While its models are listed, arrow to a model row and press
   `Enter`. **Expect:** notice `model switched to <id> (Manual)`;
   the chip shows the model.
5. Negative checks: reopen the form and confirm with an empty Name —
   **expect** the form stays open with `! a provider needs a name
   and a base URL`. Type the existing name `Manual` with any URL —
   **expect** `! a provider named Manual already exists`. `Esc`
   cancels.

## 2. Credential storage (stored provider + consent)

Do this with a provider whose definition uses a stored credential.
If you don't have one, hand-edit `ai.toml` first (quit gev, add an
entry with `auth = "stored"` and `credential = "manual-main"`, plus
`[gevcard]` with `storage = "file"` to force the plaintext path this
step exercises), restart gev, press `a`, `Ctrl+P`.

1. Select the stored provider's row, press `Ctrl+K`.
   **Expect:** the `stored credential — <provider>` form, showing
   `Credential : manual-main` and an empty masked Key field.
2. Type the key. **Expect:** the field shows one `•` per character —
   the key itself never appears on screen.
3. Press `Enter`. **Expect:** the form stays open and asks, in the
   accent colour: `storing this key would use the plaintext file
   backend (gevcard.toml, owner-only permissions) — press y to
   approve, any other key to cancel`. (With `[gevcard] storage =
   "keyring"` instead, no prompt appears and step 4's notice names
   the keyring.)
4. Press any key other than `y` (e.g. `x`). **Expect:** the form
   stays open with `! plaintext storage was not approved — the key
   was not stored`. Nothing was written.
5. Press `Enter` again, then `y` at the prompt. **Expect:** the form
   closes; notice `credential manual-main for <provider> stored in
   the plaintext file backend (gevcard.toml)`. `gevcard.toml` now
   exists beside `ai.toml`; the key is in it, bound to the provider's
   endpoint — and in neither `ai.toml` nor `state.toml`.
6. The provider's `· key not set` tag (if it showed one in the
   switcher) is gone on the next `Ctrl+P`.

## 3. Connection testing

1. `Ctrl+P`, select the provider from step 1 or 2, press `Ctrl+T`.
   **Expect:** notice `testing <name> sends one minimal chat
   request, which can incur a provider charge — press Ctrl+T again
   to run it`. Nothing has been sent yet.
2. Press `Ctrl+T` again. **Expect:** `testing <name>'s connection…`,
   then two separate notices, e.g. `<name>: models endpoint OK
   (N models)` and `<name>: chat request OK — the provider
   answers`. A provider without a chosen model reports `no model is
   chosen for it, so no chat request was sent` for the chat step; a
   dead endpoint reports the two steps' failures separately.

## 4. Authenticated conversation

1. Close the dropdown (`Esc`), click a section (or leave the cursor
   on one), type a question in the panel input, press `Enter`.
   **Expect:** the send preview, then the streamed answer with its
   usage line. For the stored provider from step 2 this send
   resolves the key from the credential store — if the provider's
   Base URL is later changed (step 6), the same send refuses with an
   origin mismatch until the key is stored again; that binding is
   the E4 rule working, not a bug.

## 5. Restart persistence

1. Quit gev (`q`), restart it on the same file, press `a`.
   **Expect:** the provider added in step 1 is in the switcher; the
   provider/model you last selected is active (the chip names it);
   the stored credential from step 2 still resolves (no `key not
   set` tag). All of it survived in `ai.toml` / `state.toml` /
   `gevcard.toml` — no re-entry needed.

## 6. Editing (incl. rename)

1. `Ctrl+P`, select `Manual`'s row, press `Ctrl+E`. **Expect:** the
   `edit provider — Manual` form, prefilled.
2. Change the Model to another id, `Enter` through to confirm.
   **Expect:** notice `provider Manual saved (in ai.toml)`; the
   chip and the switcher's model rows follow.
3. Reopen the edit form, change the Name to `Renamed`, confirm.
   **Expect:** `provider Renamed saved (in ai.toml)`; the switcher
   lists `Renamed`; if `Manual` was the selected provider, the
   selection followed the rename (the chip names `Renamed`).
4. Edit a stored provider's Base URL to a different endpoint and
   confirm. **Expect:** the extra notice `<name>'s endpoint changed
   — its stored credential stays bound to the old endpoint and will
   be refused until the key is stored again (Ctrl+P, then Ctrl+K)`.

## 7. Switching

1. `Ctrl+P`, select a different provider row, `Enter`. **Expect:**
   the chip switches; a keyless/missing-key provider draws its
   `key not set` notice naming the fix.
2. Pick a different model for it. **Expect:** `model switched to
   <id> (<provider>)`; the choice is remembered per provider across
   restarts (step 5's file set).

## 8. Removal (incl. the block)

1. `Ctrl+P`, select an unneeded provider's row, press `Delete`.
   **Expect:** notice `press Delete again to remove <name> — …`;
   nothing is removed yet. Press `Delete` again. **Expect:**
   `provider <name> removed (from ai.toml)` (or `from state.toml`);
   the row is gone from the switcher.
2. Now remove the provider that is currently SELECTED (make one
   active first if needed). **Expect:** the removal notice, plus
   `<name> was the selected provider — sends stay blocked until you
   explicitly select a provider (Ctrl+P)`, and the blocked-selection
   notice (`the selected provider "<name>" can't be used — sending
   is blocked …`). A send now refuses — the remaining providers are
   NOT silently substituted.
3. `Ctrl+P` and explicitly select any remaining provider.
   **Expect:** sends work again for the provider you chose.
   (Related case, if you ever meet it: a provider defined in both
   `ai.toml` and `state.toml` whose `ai.toml` entry is removed
   while selected leaves its state definition standing in the
   list, under a block. Selecting that name in the switcher then
   answers `<name> selected — its removal block is lifted`, and
   sends to the standing definition work.)
4. Credential cleanup: if a removed provider was the only user of a
   stored credential, the removal announced `… stored credential is
   now orphaned`. The credential stays in the store (by design —
   orphan reporting, A6f); it can be deleted from the credential
   form (`Ctrl+K`) of any provider that references the same
   credential id, with `Ctrl+D`.

## Pass criteria

- Every **Expect** above matches what the panel shows; in
  particular: no step sends anything before its disclosure (step
  3), no key ever appears on screen or in `ai.toml`/`state.toml`
  (step 2), no removal silently substitutes another provider
  (step 8), and everything from steps 1–2 is still in force after
  the restart (step 5).
