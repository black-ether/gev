# A8H-RECOVERY — `gev -c "instruction"` command generation

Status: **COMPLETE + STAGED** on `windows-w5-verify` and
`wip/a8h-checkpoint`, awaiting Jojo's review + Windows
verification. A8i and A9 NOT begun. Baseline: `fd35372`
(A8g accepted, the A8 integration baseline closed).

Commits: `95f037b` (implementation + in-process tests),
`f588993` (binary tests), plus this record.

## What was built (gev-cli only; no other package touched)

`gev -c "instruction"` generates ONE shell command for the
instruction and prints it. **Generation only** — there is no
code path from the generated text to a shell: the reply is
cleaned, printed to stdout, and the process exits. The form
rides the ask path wholesale: `prepare` (resolution,
first-run setup, the provider-driven key gate), the A8d
pre-dispatch freshness gate at the dispatch boundary, then
the turn — a bare turn (no document) under a dedicated
command prompt. Stateless (an override `-c` writes no
state, pinned), unlogged by default (`--log` composes
exactly as with ask, pinned both ways). No document
context and no pipes in v1: a content-bearing pipe beside
`-c` is a usage error (exit 2); a whitespace-only pipe is
no input at all, by the ask route's standing rule (pinned
at binary level). No new dependencies — the CI
dependency-boundary is untouched and gev links no
rrg/tree-sitter still.

Grammar: `-c` is recognised while the leading ask flags
are scanned. `--log`, `--provider`, `--model` and
`--shell` may precede it; `-c` takes exactly one
instruction token; after it only flags may follow
(`gev -c "…" --shell pwsh` is the natural shape). A second
bare token is an `ExtraArgument` usage error; `--file`
with `-c` is a `NotWithCommand` usage error; a `-c` after a
question token is just question text (the ask route owns
it). Help gained two terse lines (the `-c` form and the
`--shell` line); the terse-help pin's bound was re-based
16 → 18, named in the test.

## The shell ruling, as implemented

Jojo's ruling (2026-12-08) governs, and the plan's A8h
section was amended to match it in this checkpoint:

- **5.1 ≠ 7, in both directions.** `--shell powershell`
  is the Windows PowerShell 5.1 dialect; `--shell pwsh`
  is the PowerShell 7 dialect. Supported names:
  `powershell, pwsh, cmd, bash, sh, zsh, fish` — an
  unknown name is a usage error listing them, decided in
  the parse before any configuration is loaded.
- **Explicit `--shell` always beats detection.**
- **Detection is environment evidence only** — no
  process-tree walking, no detection framework, no
  spawning shells. The OS is never the sole basis;
  `cfg!(windows)` only decides which evidence to read:

  | Evidence | Dialect | Basis |
  |---|---|---|
  | `PSModulePath` entry contains `PowerShell\7`, or `\PowerShell\Modules` (per-user layout) | PowerShell 7 | detected |
  | `PSModulePath` entry contains `WindowsPowerShell` | Windows PowerShell 5.1 | detected |
  | no PowerShell footprint, `COMSPEC` present | cmd | detected |
  | no evidence (Windows) | Windows PowerShell 5.1 | **fallback** |
  | `$SHELL` basename ∈ {bash, zsh, fish, sh} | that shell | detected |
  | `$SHELL` unnamed or absent (Unix) | sh | **fallback** |

  The pwsh per-user check keys on `\powershell\modules`
  WITH its leading separator: the 5.1 path
  `…\WindowsPowerShell\Modules` contains the substring
  `powershell\modules` but never `\powershell\modules`,
  so 5.1's own layout cannot trip the pwsh rule. The
  table is pinned over synthetic env maps in
  `shell_detection_reads_the_env_evidence`.
- **The prompt names the dialect, never an invented
  version.** Exact versions are not env-reliable, so the
  prompt speaks family-level dialects ("Windows
  PowerShell 5.1", "PowerShell 7", "cmd", "bash", …).
  On the fallback basis it additionally asks for the
  family's broadly-compatible syntax.
- **The choice is visible:** the stderr progress line
  reads `gev: generating command (PowerShell 7)…`, and
  `gev: generating command (Windows PowerShell 5.1,
  fallback)…` when the basis is the fallback.

### The command prompt (verbatim, `{name}` = dialect)

> You are a shell command generator. The user's shell is
> {name}. Reply with exactly one command, in {name}
> syntax, that does what the instruction asks. Output
> the command and nothing else: no Markdown code fences,
> no explanation, no comments, nothing before or after
> the command.

Fallback basis appends: "The exact shell could not be
determined, so use broadly compatible {family} syntax
and avoid version-specific features." The prompt is a
CLI-owned constant builder (`command_system_prompt`),
separate from the blank ask prompt and from the editor's
prompts; the ask's wire behaviour is unchanged (the
shared `run_turn` now takes its announce line and system
prompt from its dispatch boundary; the ask passes its
own, byte-identical to before).

### Output rules

Stdout is the cleaned command text plus one trailing
newline — nothing else. Cleaning: trim surrounding
whitespace; strip ONE surrounding Markdown fence when
the model disobeyed (the fence's language-tag line goes
with it); anything else verbatim (a command containing
backticks is untouched — pinned). Diagnostics and the
progress line are on stderr. Exit codes 0/1/2 as
established.

## Tests (all against the blocking stub)

In-process (gev-cli unit, 70 → 80, +10):

- `command_form_parses_in_its_flag_region` — the plain
  form; `--shell` on both sides of `-c`; `--log` /
  `--provider` / `--model` composing; a question merely
  mentioning `-c` stays the ask route's.
- `command_form_shapes_are_usage_errors` — missing
  instruction, unknown shell (the error lists the
  supported set), a second bare token, `--file` with
  `-c`; all exit 2 through `run()`.
- `command_form_refuses_a_piped_document` — a
  content-bearing pipe beside `-c` is exit 2 in the
  route, before configuration.
- `shell_names_distinguish_the_powershell_dialects` —
  the name table, 5.1 vs 7.
- `shell_detection_reads_the_env_evidence` — the full
  detection table over synthetic env maps, including
  the 5.1 per-user path NOT tripping the pwsh rule.
- `the_command_prompt_names_the_dialect` — prompt
  content per dialect and basis; no editor text; the
  fallback's compatible-syntax sentence.
- `command_output_cleaning_strips_one_fence` — fenced
  (tagged/untagged/single-line), unfenced verbatim,
  multi-line preserved, backticks untouched.
- `a8h_command_flow_sends_the_dialect_prompt` — the
  flow stub's recorded bodies: explicit pwsh sends
  "The user's shell is PowerShell 7." (and not the 5.1
  name); explicit powershell sends the 5.1 name.
- `a8h_command_dispatch_refuses_a_freshness_change_with_zero_requests`
  — the endpoint moves after `prepare`; the command
  dispatch hits the same A8d gate and refuses; zero
  requests reached the stub.
- `a8h_command_overrides_compose_and_write_no_state` —
  `--provider`/`--model` land on the wire; ai.toml and
  state.toml bytes are unchanged afterwards.

Binary level (new file `cli/tests/cli_command.rs`, 8):

- `command_generation_prints_the_bare_command` — stdout
  is exactly the command; the progress line names the
  dialect; the wire prompt and instruction verified;
  config bytes unchanged.
- `command_generation_distinguishes_the_powershell_dialects`
  — pwsh vs powershell at the real binary, prompts and
  progress lines both.
- `a_fenced_reply_prints_without_the_fence`.
- `the_generated_command_is_never_executed` — the stub
  answers `touch gev-a8h-sentinel.txt` aimed at the
  child's working directory; the text is printed and
  the sentinel does NOT exist afterwards.
- `command_form_usage_errors_send_nothing`.
- `command_form_refuses_a_piped_document` — content
  pipe → exit 2, zero requests; whitespace pipe → the
  generation proceeds.
- `command_overrides_apply_once_and_never_persist` —
  the override model is on the wire; a following plain
  ask resolves the standing model again.
- `command_logging_is_opt_in_only` — no log directory
  without `--log` (even with `GEV_AI_LOG_DIR` set);
  `events.jsonl` lands with it.

One honest note: a single `cli_delegate` test failed
once in a mid-checkpoint full-suite run in this sandbox
and passed on the immediate re-run and three further
consecutive runs — the same transient process-spawn
flake recorded at A8c and A8e follow-up 3. A8h touches
neither delegation nor the verb routes; no code was
changed in response.

## Counts and size

| Package | Baseline (fd35372) | A8h |
|---|---|---|
| rrg (root) | 259 | 259 |
| gev-ai | 307 | 307 |
| gev-editor (tui) | 551 | 551 |
| gev-cli | 114 | **132** (+18) |
| **Grand total (Linux)** | **1231** | **1249** |

gev-cli 132 decomposed: unit 80, cli_ask 11,
cli_command 8 (new), cli_delegate 9, cli_model 4,
cli_pipes 17, cli_setup 3. Expected Windows total:
**1246** (the standing −3 delta lives in gev-ai's lib,
untouched). Goldens untouched.

gev release: **9,412,832 B** (A8g: 9,398,240 B;
+14,592 B measured).

## Jojo's manual subset (Windows)

Aligned with `~/workspace/rrg-a8h-verification-checklist.md`:

0. **Ritual:** `git pull`, rebuild the `cli/` manifest,
   confirm `target\release\gev.exe` is this build.
1. From your pwsh terminal in `~\scripts\rrg`:
   `gev -c "show the 5 most recent commits with their dates"`
   — the progress line names **PowerShell 7** (detected
   from the pwsh footprint); from a Windows PowerShell
   5.1 window the same command names **Windows
   PowerShell 5.1**. Stdout is exactly one command; run
   it yourself and confirm it does what was asked.
2. From a `cmd.exe` window:
   `gev -c "list files changed in the last day"` — the
   progress line says cmd and the output is cmd syntax.
3. `--shell` beats detection: from PowerShell,
   `gev -c "find all rust files over 100kb" --shell bash`
   names bash; `gev -c "anything" --shell tcsh` is the
   usage error listing the supported names.
4. **The dialect check:** `gev -c "run git status and
   if it succeeds show the diff stat"` — under pwsh an
   `&&` answer is correct syntax; repeat with
   `--shell powershell` and the answer should be
   5.1-compatible (no `&&`).
5. Raw-output discipline: `gev -c "create a zip of the
   docs folder named docs-backup.zip"` — stdout is the
   bare command; `gev -c "…" | Set-Clipboard` puts only
   the command in the clipboard.
6. Never executes, by hand: in a scratch folder with
   `keepme.txt`, `gev -c "delete keepme.txt"` prints
   the delete command and `keepme.txt` still exists.
7. Same rails: a `-c` with `--provider`/`--model`
   leaves `gev model` status unchanged afterwards; a
   plain `-c` writes no session log.
8. Out of scope in v1: `git log -5 | gev -c "summarize"`
   is a usage error (exit 2), not a document mode.
