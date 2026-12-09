# A8 Manual Verification — the standalone gev product, end to end

The Windows acceptance pass for the whole A8 product (checkpoints
A8a–A8f, integrated at A8g). Each numbered section is one surface;
every step names the command and the visible outcome to expect.
Most of this was covered piecemeal by the per-checkpoint manual
subsets; this is the single pass over the integrated product, in
the A6G pattern.

**Before you start — the stale-binary ritual.** Both false alarms
during A8 verification were pre-pull binaries. From the repo root:

```
git pull
cargo build --release --manifest-path cli\Cargo.toml
cargo build --release --manifest-path tui\Cargo.toml
cargo build --release
```

All three binaries land as siblings in `target\release\` (the
shared target dir). Run everything from there. Config lives in
`%USERPROFILE%\.config\gev\` (`ai.toml`, `state.toml`,
`gevcard.toml`).

**The scratch-home variant.** To run sections 1–2 without touching
your real configuration, point HOME at a scratch directory first
(`$env:HOME = "$PWD\scratch-home"` in a throwaway PowerShell) — the
automated form of exactly this sequence runs against a stub in CI
(`a8g_clean_home_end_to_end_sequence`).

## 1. First run and the ask

1. In the scratch home (or with the config folder renamed aside):
   `.\gev.exe "what is the capital of France?"` — the first-run
   setup opens in the terminal: pick OpenRouter or Custom, enter
   the endpoint if Custom, paste the API key (the mask grows one
   `•` per character — pasting included), discovery runs, pick a
   model. The same invocation then answers the question.
2. `.\gev.exe "what is the capital of Germany?"` — no setup this
   time; the progress line names the provider and model on stderr,
   the answer alone is on stdout.
3. `.\gev.exe main.rs` — refused locally, exit 2, with the
   `gev open` hint. Nothing is sent: a path-like token is a typo
   guard, and there is no override.

## 2. `gev model`

1. `.\gev.exe model` in a terminal — the picker opens: providers
   with their models, the current one marked `*`. `↑`/`↓` move;
   `/` filters by name or model.
2. `Enter` on a provider — discovery runs and the model page
   opens; type letters to filter the models (Backspace widens,
   Esc clears, then backs out). Picking a model makes that
   provider current with that model. On an OpenRouter provider
   the rows carry `· 128k ctx · vision · tools` annotations where
   the provider reports them; on DeepSeek they carry none.
3. `r` on a provider — replace its key (masked entry, consent as
   your storage policy requires). `a` — add a provider: name →
   endpoint → key → discovery → model. No auth-type question is
   asked; new providers are Stored. `d` — remove, after an inline
   y/n: the aftermath line reports the credential's fate
   (still-referenced or orphaned — never silently deleted).
4. Piped: `.\gev.exe model` and `.\gev.exe model list` print the
   plain status/list. No endpoint URL appears in status, list, or
   the picker rows. `.\gev.exe config` — a usage error pointing at
   `gev model`.

## 3. Editor delegation

1. `.\gev.exe open some\file.rs` — gev-editor opens on the file
   (gev.exe finds it beside itself first, then on PATH).
2. `.\gev.exe new notes.txt` — the editor's new-file flow.
3. Rename `gev-editor.exe` away and repeat step 1: a named error
   lists where it looked, exit 1 — while `.\gev.exe "a question"`
   still answers (Lite works without companions).

## 4. Pipes and files

1. `git log -5 --oneline | .\gev.exe "summarize these"` — the
   piped text is the document; the summary is about the commits.
2. `echo "what is the capital of France?" | .\gev.exe` — the pipe
   is the question.
3. `.\gev.exe --file src\main.rs "what does the main function do?"`
   — the file is the document, read once into a snapshot.
4. `.\gev.exe --file src\main.rs` with a pipe also attached —
   refused as ambiguous (two document sources), exit 2.
5. `.\gev.exe --provider <other> "one question"` — answers through
   the named provider for this invocation only; `.\gev.exe model`
   afterwards still shows your standing selection.

## 5. W2 — removal while a panel is open

1. Open a file in gev-editor, open the AI panel (`a`).
2. In a second terminal: `.\gev.exe model rm <the provider the
   panel is using>` (or edit its endpoint with the editor closed
   elsewhere — any of: removal, endpoint, auth, model change).
3. Back in the panel, ask a question and press Enter — the send
   is REFUSED and names what changed; nothing was transmitted.
   Press Enter again — the panel has reconciled to the fresh
   configuration, and the question sends under it.

## 6. Logging — off by default, redacted when on

1. Set a log directory (`log_dir` in ai.toml, or
   `$env:GEV_AI_LOG_DIR`). Ask several questions WITHOUT `--log`:
   no session directories appear in the log directory.
2. `.\gev.exe --log "what is the capital of France?"` — one
   session directory appears (`events.jsonl` + `payloads\`).
3. Search the whole log directory for your API key
   (`Select-String -Recurse` or any grep): it must appear
   NOWHERE. The automated form of this check, with a canary key
   embedded in a question and in a `--file` document, runs in the
   suite (`a8g_log_redaction_verified_across_ask_document_and_model_flows`).

## 7. Restart persistence

Quit everything, reopen: providers, selection, models and stored
keys are as you left them, in both hosts — the editor's panel and
`gev model` show the same configuration, because there is only
one configuration.
