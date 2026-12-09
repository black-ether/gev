# A6g Manual Verification — provider setup entirely through the editor

A walk through the actual editor, for Jojo's Windows acceptance run of
the A6g completion. Every step names the keys to press and the visible
outcome to expect (the panel's own labels and notice texts, as they are
in the code). Run it in the `windows-w5-verify` checkout: `cargo run -p
gev -- <some source file>` (or the built `gev.exe`) on any file.

**The acceptance shape:** a clean configuration, two providers with
different keys, set up entirely in the editor — no TOML editing, no
environment variables, no Ctrl+K. The keys are entered once each,
masked; they persist across quitting gev AND the terminal.

Conventions: "the chip" is the panel title (`ask · <provider> ·
<model>`). Notices are the muted lines the panel adds to its own
transcript. Config files live in `%USERPROFILE%\.config\gev\`
(`ai.toml`, `state.toml`, `gevcard.toml`).

**Mouse and arrows work too** (follow-ups 3–4): every dropdown row
and every provider-form row is clickable — a click on a dropdown row
does exactly what `Enter` on it does, and a click on a form row
focuses it (a click on the Auth row cycles it, a click in a text
row places the cursor). In the provider form, `↑`/`↓` move between
fields exactly like `Tab`/`Shift+Tab`. The steps below name keys;
the mouse equivalents are interchangeable with them.

**Same-page key entry** (follow-up 5): in the ADD flows the API
key is a masked row in the setup form/page itself — the custom
form's rows are Name → Base URL → API key → Auth, and a preset
pick opens a setup page carrying only the key row and Auth. One
confirm creates the provider and stores the key; the separate
`stored credential` entry form now appears only when an EXISTING
unauthenticated provider is selected (its re-prompt) or for
Replace key.

**Two dropdowns** (follow-up 4): the switcher is split. `Ctrl+P`
opens the **provider dropdown** (providers, the replace-key row,
`+ add provider…`). `Tab` (or `→`) inside it moves to the **model
dropdown** for the active provider; `Tab`/`←` there moves back.
Clicking the chip works segment by segment too: the provider name
opens the provider dropdown, the model name opens the model
dropdown. With no provider set up, the chip's model segment reads
`-/-` and there is no model dropdown. Model choice lives ONLY in
the model dropdown — no form has a Model field any more.

## 0. Clean configuration

- Quit gev. Rename your existing config directory aside:
  `%USERPROFILE%\.config\gev` → `gev-old` (this also sets aside the old
  OpenRouter entry that carried `credential = "moyu-main"`).
- **Also clear the OS credential store** — renaming the folder is NOT
  a clean slate on its own. If the storage backend in force was the
  keyring, the stored keys live in Windows Credential Manager (service
  `gevcard`, username = the credential id), not in the folder. Open
  Control Panel → Credential Manager → Windows Credentials and delete
  every `gevcard` entry there. (The file backend needs nothing extra:
  `gevcard.toml` renames aside with the folder.) This matters because
  a re-added provider's generated id (e.g. `openrouter-main`) could
  otherwise silently resolve the OLD key — and the automatic key
  prompt in steps 1–2 would never appear, corrupting the acceptance.
- Open a NEW PowerShell window. Set no environment variables.
- Start gev on a source file. Press `a`.
- **Expect:** gev creates a fresh `ai.toml` from its template and
  the ask panel opens on the default provider, **OpenRouter** —
  which is a *stored* provider in the template, with no credential
  stored yet. So the **masked key entry opens by itself**: the
  `stored credential — OpenRouter` form, an empty Key field. No
  notice tells you to set an environment variable, and you press
  nothing to get here. That prompt is provider 1's setup — §1
  continues it. (If you press `Esc` instead, the provider stays
  configured but unauthenticated, and selecting OpenRouter in the
  switcher reopens the same prompt.)

## 1. Provider 1 — the default OpenRouter, stored key, discovery, model

1. The key entry is already open from §0 (or reopen it: `Ctrl+P`,
   select OpenRouter's row, `Enter` — the prompt reappears because
   its credential is missing). Type your OpenRouter API key.
   **Expect:** one `•` per character — the key never appears on
   screen. Press `Enter`.
   - If your credential store is the plaintext file backend, the form
     now asks, in the accent colour: `storing this key would use the
     plaintext file backend (gevcard.toml, owner-only permissions) —
     press y to approve, any other key to cancel`. Press `y`.
     (Any other key stores nothing and says so; pressing `Enter`
     again re-arms the same prompt.)
   - **Expect:** notice `credential openrouter-main for OpenRouter
     stored in …` (the keyring, or the plaintext file backend). The
     identifier `openrouter-main` is the template default's own; you
     never typed it and never need it.
2. **Expect:** the **model dropdown opens by itself** on OpenRouter
   with its **model list loading, then populated** — discovery ran
   automatically once the key was stored. No chat request was sent
   and no connection test was required. Arrow to a model, press
   `Enter`. **Expect:** notice `model switched to <id> (OpenRouter)`;
   the chip shows the model. (The model dropdown's header reads
   `models for OpenRouter · Tab providers · type to filter · Enter pick`.)
   While OpenRouter is the active provider, the **provider**
   dropdown (`Ctrl+P`, or `Tab` back from the model dropdown) also
   shows a `replace key — OpenRouter` row (used in §6) — a stored
   provider's key management, right in the switcher.
   *If discovery fails or the endpoint has no model list:* the
   model dropdown shows the current-model row and a
   `type a model name…` row — pick that row and type the model id;
   it saves exactly like a pick. The flow does not dead-end.
3. Close the dropdown (`Esc`), click a section, type a question,
   press `Enter`. **Expect:** the send preview, then the streamed
   answer with its usage line.

## 2. Provider 2 — a Custom provider (your other endpoint), a different key

1. `Ctrl+P`, arrow to `+ add provider…`, `Enter`. **Expect:** a
   **preset menu** opens (`add provider — pick a preset …`). Note
   what is NOT in it: OpenRouter. It is already set up (provider 1),
   so the menu hides it — a preset that cannot be set up is never
   offered. Only `Custom…` remains. (On a config where OpenRouter
   was not set up, the menu would list it, and picking it would
   open a minimal **setup page** — just an **API key** row and
   **Auth**, under the preset's name; nothing is created until
   that page confirms, and `Esc` leaves nothing behind.)
2. `Enter` on `Custom…`. **Expect:** the add form opens with exactly
   four rows, in this order: **Name**, **Base URL**, **API key**,
   **Auth** (no Preset row, no Model row). Type your provider's
   name (e.g. `Moyu` or `DeepSeek` — any provider other than
   OpenRouter is set up as Custom). `Tab` to Base URL and type
   **its endpoint yourself** (e.g. `https://www.moyu.cn/v1`, or
   DeepSeek's endpoint).
3. `Tab` to the **API key** row and type **this provider's own
   key** (different from provider 1's). **Expect:** one `•` per
   character — the key is a row in this same form now
   (follow-up 5); no separate key entry opens after setup. Auth
   stays `stored`.
4. `Tab` to Auth, `Enter` — the ONE confirm. **Expect:**
   `provider <name> added …`; if the plaintext consent prompt
   appears, it appears **inside this same form** (press `y` to
   approve; any other key stores no key and leaves the provider
   created but unauthenticated — it is not rolled back). Then
   `credential <name>-main for <name> stored in …`, the **model
   dropdown** opens, and **this provider's** models load. Pick
   one.
5. Ask a question. **Expect:** a streamed answer. Each provider's key
   went only to its own endpoint — that is the origin binding: a key
   stored for one endpoint is refused, never sent, at another.

## 3. The automatic prompt, on purpose (cancel and re-select)

1. `Ctrl+P`, press `Enter` on provider 1's row to switch to it,
   then `Enter` again to open its edit form. OpenRouter matches a
   preset, so its edit form is the **minimal view**: an `API KEY:`
   section with **Replace key** and **Delete key** rows, and the
   **Auth** row — no Name, no Base URL, no Model (those are the
   preset's, not editable here). `Tab` once to the **Delete key**
   row. Press `Enter` (the row arms: `press Enter again to
   delete…`), press `Enter` again.
   **Expect:** notice `the stored credential openrouter-main was
   deleted — OpenRouter now has no key in the store`. The provider
   itself is untouched.
2. Reopen the switcher with `Ctrl+P`, arrow to OpenRouter's row,
   press `Enter` to select it.
   **Expect:** the masked key entry **opens automatically** — because
   the selected provider's credential is missing. Press `Esc`.
   **Expect:** notice `OpenRouter: no key stored — it stays
   configured but unauthenticated; select it again to enter a key`.
3. Select OpenRouter again (`Ctrl+P`, `Enter` on its row).
   **Expect:** the key entry reopens. Re-enter the key (`Enter`, `y`
   if asked). Models reload; pick the model again if needed.

## 4. Switching

1. `Ctrl+P`, select provider 2's row, `Enter`. **Expect:** the chip
   switches; no key prompt (its credential is present); its models
   load. Send a question — the answer streams.
2. Switch back to provider 1 the same way and send again.
   **Expect:** each send uses the selected provider's own endpoint
   and key.

## 5. Persistence across a complete restart

1. Quit gev (`q`). **Close the PowerShell window entirely.** Open a
   new PowerShell window; set no environment variables.
2. Start gev on the same file, press `a`.
   **Expect:** both providers are in the switcher; the last selected
   provider/model is active (the chip names it); **no key prompt**
   (both credentials resolve from the store); a question sends and
   streams. Everything survived in `ai.toml` / `state.toml` /
   the credential store — no re-entry, no env vars.

## 6. Editing, key replacement, removal

1. **Replace a key:** `Ctrl+P` (provider 2 must be the active
   provider — `Enter` on its row switches to it if it isn't), then
   `Enter` on the **`replace key — <name>`** row. **Expect:** the
   masked key entry opens. Type the replacement key, `Enter`, `y`
   if asked. **Expect:** `credential <name>-main for <name> stored
   in …`, and discovery refreshes for the provider. (The same
   replace also lives in the edit form's Replace-key row.)
2. **Edit a field:** reopen provider 2's edit form (a Custom
   provider, so it shows Name + Base URL + Auth + the key rows —
   still no Model row anywhere), change the Base URL, `Enter` on
   the Auth row. **Expect:** notice `provider <name> saved (in
   ai.toml)`. (Renaming also works from this form; the selection
   follows the rename.) Changing the **model** is not done here:
   it lives in the model dropdown (`Tab` from the provider
   dropdown), or its `type a model name…` row.
3. **Remove:** `Ctrl+P`, select provider 2's row, press `Delete`.
   **Expect:** the switcher itself shows, under its header,
   `press Del again to remove <name> — this cannot be undone`
   (the transcript carries the longer notice too). Arrow keys do
   NOT cancel the arm — you can navigate away and back. Press
   `Delete` again on provider 2's row. **Expect:** `provider
   <name> removed (from ai.toml)`; the row is gone. If it was the selected provider, the
   extra notice says sends stay blocked until you explicitly select
   a provider — nothing is silently substituted.
4. Re-add provider 2 later any time by repeating §2 — removal is
   not part of acceptance, just proof the editor covers it.

## 7. Optional: the billable connection test

`Ctrl+T` works with the panel open, with or without the switcher:
in the provider dropdown it tests the selected provider row;
without the switcher it tests the active provider. **Expect:** notice
`testing <name> sends one minimal chat request, which can incur a
provider charge — press Ctrl+T again to run it` (in the provider
dropdown, the armed state also shows under its header). Nothing has been
sent. Press `Ctrl+T` again to run it: the models step and the chat
step report separately. On the `+ add provider…` row, `Ctrl+T`
(and `Delete`) answer `select a provider row to …` — they never
silently do nothing. In the model dropdown and the preset menu,
`Delete`/`Ctrl+T` answer `provider operations live in the provider
list — Tab switches lists` — they act on providers only. This test
is **never** part of setup.

## Failure classes you may meet (each reports as itself; only a
## genuinely missing credential ever opens the key entry)

- **Rejected authentication** (the endpoint answers 401/403): the
  send/discovery reports the rejection — gev does not loop the key
  prompt at you. Fix the key via the edit form's Replace-key row.
- **Credential store unavailable** (policy error, service down):
  notices name the store problem; no key prompt opens.
- **Origin mismatch** (a provider's Base URL was changed after its
  key was stored): sends refuse, naming the binding — the key is
  never sent to the new endpoint. Re-store via Replace-key to bind
  it to the new endpoint.
- **Network failure**: reported as a network failure (in discovery or
  a send), not as a missing key.

## Pass criteria

- Every **Expect** above matches what the panel shows; in
  particular: both providers were set up, keyed, model-picked and
  used **without editing TOML or setting any environment variable**;
  there is no key-entry shortcut — the key entry appeared **automatically** exactly
  when a selected provider's credential was missing (§0–§1, §2.3,
  §3.2) and at no other time; cancelling it left the provider
  configured but unauthenticated (§3.2); each key went only to its
  own endpoint (§2.5); and everything still worked after quitting
  gev **and** the terminal (§5).
