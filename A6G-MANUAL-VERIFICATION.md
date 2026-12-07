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
- **Expect:** the ask panel opens on the built-in OpenRouter provider
  (gev's default). It wants a key it doesn't have, so a setup notice
  says so — and, because OpenRouter's method here is the legacy env
  one, a second notice **offers conversion** to a stored key. You will
  not need it: step 1 adds your own providers. (Nothing about the
  built-in default is part of acceptance; it is simply what a clean
  config starts with.)

## 1. Provider 1 — a preset (OpenRouter), stored key, discovery, model

1. Press `Ctrl+P`. **Expect:** the switcher dropdown; its header reads
   `providers · models for OpenRouter · ^E edit · Del remove · ^T test`, followed by the provider rows and a `+ add provider…`
   row.
2. Arrow down to `+ add provider…`, press `Enter`. **Expect:** the
   `add provider` form. Rows: **Preset** (OpenRouter, prefilled),
   **Name** (`OpenRouter`), **Base URL**
   (`https://openrouter.ai/api/v1`), **Auth** (`stored`), **Model**
   (empty). There is no API-key-env row and no credential-id row —
   stored is the default and the id is generated internally.
3. Leave everything as it is (you may type a Model now, or leave it
   empty and pick from the discovered list in step 5). `Tab` to the
   Model row, press `Enter`.
   **Expect:** notice `provider OpenRouter added (saved to ai.toml)`
   — and the **masked key entry opens by itself**: the
   `stored credential — OpenRouter` form, an empty Key field. Nobody
   asked you to press anything to get here.
4. Type your OpenRouter API key. **Expect:** one `•` per character —
   the key never appears on screen. Press `Enter`.
   - If your credential store is the plaintext file backend, the form
     now asks, in the accent colour: `storing this key would use the
     plaintext file backend (gevcard.toml, owner-only permissions) —
     press y to approve, any other key to cancel`. Press `y`.
     (Any other key stores nothing and says so; pressing `Enter`
     again re-arms the same prompt.)
   - **Expect:** notice `credential openrouter-main for OpenRouter
     stored in …` (the keyring, or the plaintext file backend). The
     identifier `openrouter-main` was generated for you; you never
     typed it and never need it.
5. **Expect:** the switcher reopens on OpenRouter with its **model
   list loading, then populated** — discovery ran automatically once
   the key was stored. No chat request was sent and no connection
   test was required. Arrow to a model, press `Enter`.
   **Expect:** notice `model switched to <id> (OpenRouter)`; the chip
   shows the model.
   *If discovery fails or the endpoint has no model list:* the
   switcher shows the current-model row instead — reopen the edit
   form (`Ctrl+E`) and type the model id into the Model field.
   The flow does not dead-end.
6. Close the dropdown (`Esc`), click a section, type a question,
   press `Enter`. **Expect:** the send preview, then the streamed
   answer with its usage line.

## 2. Provider 2 — a Custom provider (your other endpoint), a different key

1. `Ctrl+P`, arrow to `+ add provider…`, `Enter`.
2. On the **Preset** row press `→` once: the preset becomes
   **Custom**, and the prefilled Name/Base URL clear. `Tab` to Name
   and type your provider's name (e.g. `Moyu` or `DeepSeek` — any
   provider other than OpenRouter is set up as Custom). `Tab` to
   Base URL and type **its endpoint yourself** (e.g.
   `https://www.moyu.cn/v1`, or DeepSeek's endpoint). Auth stays
   `stored`.
3. `Tab` to Model, `Enter`. **Expect:** `provider <name> added …`,
   then the masked key entry opens by itself, as in step 1.
4. Type **this provider's own key** (different from provider 1's),
   `Enter`, approve the plaintext prompt with `y` if it appears.
   **Expect:** `credential <name>-main for <name> stored in …`, the
   switcher reopens, and **this provider's** models load. Pick one.
5. Ask a question. **Expect:** a streamed answer. Each provider's key
   went only to its own endpoint — that is the origin binding: a key
   stored for one endpoint is refused, never sent, at another.

## 3. The automatic prompt, on purpose (cancel and re-select)

1. `Ctrl+P`, select provider 1's row, `Ctrl+E`. In the edit form,
   `Tab` past Model to the **Delete key — Enter — delete the stored
   key** row. Press `Enter` (the row arms: `press Enter again to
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

1. **Replace a key:** `Ctrl+P`, select provider 2's row, `Ctrl+E`.
   `Tab` past Model to the **Replace key — Enter — type a new key
   (masked entry opens)** row, press `Enter`. **Expect:** the masked key entry opens.
   Type the replacement key, `Enter`, `y` if asked. **Expect:**
   `credential <name>-main for <name> stored in …`.
2. **Edit a field:** reopen provider 2's edit form, change the Model
   to another id, `Enter` on the Model row. **Expect:** notice
   `provider <name> saved (in ai.toml)`. (Renaming also works from
   this form; the selection follows the rename.)
3. **Remove:** `Ctrl+P`, select provider 2's row, press `Delete`.
   **Expect:** `press Delete again to remove <name> — …`; press
   `Delete` again. **Expect:** `provider <name> removed (from
   ai.toml)`; the row is gone. If it was the selected provider, the
   extra notice says sends stay blocked until you explicitly select
   a provider — nothing is silently substituted.
4. Re-add provider 2 later any time by repeating §2 — removal is
   not part of acceptance, just proof the editor covers it.

## 7. Optional: the billable connection test

`Ctrl+P`, select a provider, press `Ctrl+T`. **Expect:** notice
`testing <name> sends one minimal chat request, which can incur a
provider charge — press Ctrl+T again to run it`. Nothing has been
sent. Press `Ctrl+T` again to run it: the models step and the chat
step report separately. This test is **never** part of setup.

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
  particular: both providers were created, keyed, model-picked and
  used **without editing TOML or setting any environment variable**;
  there is no key-entry shortcut — the key entry appeared **automatically** exactly
  when a selected provider's credential was missing (§1.3, §2.3,
  §3.2) and at no other time; cancelling it left the provider
  configured but unauthenticated (§3.2); each key went only to its
  own endpoint (§2.5); and everything still worked after quitting
  gev **and** the terminal (§5).
