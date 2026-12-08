# A8H-RECOVERY — `gev -c "instruction"` command generation

Status: **COMPLETE + STAGED** on `windows-w5-verify` and
`wip/a8h-checkpoint`, awaiting Jojo's review + Windows
verification. A8i and A9 NOT begun. Baseline: `fd35372`
(A8g accepted, the A8 integration baseline closed).

Commits: `95f037b` (implementation + in-process tests),
`f588993` (binary tests), plus this record.

**Corrective follow-up staged on top** (Jojo's approval,
2026-12-08): parent-process shell detection — see the
follow-up section below. Commits `de4ecba` (implementation
+ unit tests), `609e567` (live nested-shell tests), plus
the record update. The follow-up awaits Jojo's Windows
manual verification (the six-scenario matrix in its
section).

**Follow-up 2 staged on top** (Jojo's request,
2026-12-08): the generated command is copied to the
clipboard via OSC 52 — see the follow-up-2 section
below. Commit `62d4fff` (implementation + tests), plus
this record. Awaits Jojo's Windows manual verification
(the follow-up-2 manual check in its section).

**Follow-up 3 staged on top** (Jojo's ruling,
2026-12-08): on Windows the `-c` copy uses the Win32
clipboard API instead of OSC 52, and the note claims
`copied` only when the copy actually succeeded — see
the follow-up-3 section below. Commit `99a161f`
(implementation + tests), plus this record. Awaits
Jojo's Windows manual verification (the follow-up-3
manual checks in its section).

**Follow-up 4 staged on top** (Jojo's adoption,
2026-12-08): the `-c` reply cleaner strips think
blocks, and a reply that cleans down to empty is a
named generation failure — two details adopted from
aichat's cleaner via Hana's A8h reference, evaluated
against the shipped cleaner. See the follow-up-4
section below. Commit `131db1d` (implementation +
tests), plus this record. Stopped for Jojo's review.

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

## Follow-up (2026-12-08): parent-process shell detection

Jojo's hands-on found the env layer's structural limit:
environment variables describe the process *ancestry*,
not the invoking shell. Typing `bash` inside pwsh left
the pwsh `PSModulePath` footprint in gev's inherited
environment (detection said PowerShell 7 in a bash
terminal), and an independently-launched Git Bash had no
PowerShell footprint at all (detection fell back to
5.1). Both are inheritance artefacts, and they cut in
both nesting directions. The investigation
(`~/workspace/a8h-parent-detect-probe/`) proposed a
parent-process layer; Jojo approved it with binding
terms, implemented here exactly:

**Precedence, as built:** explicit `--shell` > a
recognised **immediate parent** > env detection (the
table above, unchanged) > the platform fallback.
Immediate parent ONLY — no ancestry traversal, no
recursive walk. The parent is consulted only when no
explicit shell was given.

**Implementation, per platform** (one function,
`parent_exe_name`, behind cfgs; the dialect mapping is
the pure `shell_dialect_for_parent_name`):

- **Windows:** ONE ToolHelp snapshot
  (`CreateToolhelp32Snapshot` / `Process32FirstW` /
  `Process32NextW`) via the **already-locked
  windows-sys 0.61.2** — gev-cli now names it under
  `cfg(windows)` with the one added feature
  `Win32_System_Diagnostics_ToolHelp`. **No new
  crate.** Our own entry gives the parent pid; the
  parent's entry gives its `szExeFile`; both come from
  the same point-in-time view, so no second lookup can
  race a reused pid, and no handle to the parent is
  opened. One correction to the prototype: the name
  is resolved AFTER the pass, not matched on the fly —
  the parent's entry normally *precedes* ours in the
  snapshot (it was created first), so an on-the-fly
  match would miss it.
- **Linux:** std-only — ppid parsed from
  `/proc/self/stat` (after the last `)`, since comm
  may contain spaces/parens), the parent named by
  `read_link(/proc/<ppid>/exe)`.
- **macOS:** the parent layer returns None — env
  detection only there for now, per Jojo's ruling
  (no unverified native implementation).

**Recognition set** (exe file name, normalised:
directory dropped, lowercased, one `.exe` stripped):

| Exe name | Dialect |
|---|---|
| `pwsh` | PowerShell 7 |
| `powershell` | Windows PowerShell 5.1 |
| `bash` | bash |
| `cmd` | cmd |
| `zsh` / `fish` | zsh / fish |
| `sh`, `dash` | sh (Debian's /bin/sh IS dash) |

Anything else — terminal hosts, IDEs, explorer,
interpreters, init — is unrecognised and the layer
stays silent. Every failure mode (parent exited,
snapshot/read failure, permission denied,
reparenting) degrades silently to the env layer;
detection can never make `-c` fail.

**Basis indicator preserved:** the new basis renders
on the progress line as
`gev: generating command (bash, from parent shell)…`,
distinct from Detected (no qualifier) and Fallback
(`, fallback`). On the Parent basis the command
prompt names the dialect with NO broadly-compatible
hedge — that hedge remains the fallback's alone
(pinned).

**Tests** (gev-cli +5: unit 80 → 83, cli_command
8 → 10):

- `parent_exe_names_map_to_dialects` — the
  recognition table, incl. `dash` → sh, case
  insensitivity (`PWSH.EXE`, `PowerShell.exe`),
  path reduction, and the unrecognised set staying
  silent.
- `the_parent_shell_beats_contradictory_env_evidence`
  — the precedence composition over synthetic
  inputs: pwsh-footprint env + bash parent → Bash
  (Parent); $SHELL=bash env + pwsh parent →
  PowerShell 7 (Parent); explicit beats parent;
  no parent → env behaviour exactly as before.
- `the_parent_basis_prompt_carries_no_fallback_hedge`.
- `parent_shell_names_the_invoking_shell` (binary,
  Linux) — gev spawned through script-file shell
  chains (a trailing no-op defeats the shells'
  exec-the-last-command optimisation): **bash**
  alone, **bash → sh** (the parent's exe is dash;
  the dialect is sh), and **bash → zsh** — all
  three exercised in this sandbox (the zsh leg is
  availability-probed for hosts without zsh).
- `parent_shell_beats_a_contradictory_environment`
  (binary, Linux) — parent bash with $SHELL
  claiming zsh resolves to bash on the Parent
  basis, on the progress line and on the wire.

Windows-side verification here: the production
`cfg(windows)` function, extracted verbatim,
compile-checks clean for `x86_64-pc-windows-msvc`
against windows-sys 0.61.2 (a full-crate local check
is blocked by `ring`'s build script needing MSVC's
`lib.exe`, absent on this VM — CI's windows-latest
job has the tools and builds the full crate), and
CI is green on both OSes (see below). Windows
*runtime* behaviour is Jojo's manual matrix.

**Counts and size (follow-up):** grand total
**1254 Linux** (rrg 259, gev-ai 307, gev-editor 551,
gev-cli **137**: unit 83, cli_ask 11, cli_command 10,
cli_delegate 9, cli_model 4, cli_pipes 17,
cli_setup 3). Expected Windows total: **1249** (the
standing −3 in gev-ai's lib, +3 platform-independent
unit tests; the two live parent tests are
Linux-only). Goldens untouched. gev release:
**9,416,744 B** — **+3,912 B measured** over the
A8h baseline (9,412,832 B), below the
investigation's ≈+7–15 KB prediction. Honest
scope: this Linux binary carries only the /proc
implementation; the Windows binary carries the
ToolHelp code instead (the investigation measured
≈ +7.1 KB of object code for that function), so
Jojo's `gev.exe` delta is measured on his side in
the matrix below.

**Limitations (carried from the investigation):**
exe-name recognition is a heuristic of the same
class as the env footprints — a renamed shell
binary fools it, which is why `--shell` stays above
it and the basis is printed. WSL interop presents
the Windows-side launcher as parent, not the Linux
shell; `--shell` is the answer there. The Linux
pid-reuse window (parent exits and the pid is
recycled between reading ppid and the readlink) is
microscopic and its worst case is a wrong dialect;
the Windows route is structurally race-free (one
snapshot). The `cmd /c` case resolves to Cmd — the
immediate invoker is the context the command runs
in, which is arguably correct and keeps the rule
free of special cases.

### Jojo's Windows verification matrix (the follow-up)

Ritual first: `git pull`, rebuild the `cli/`
manifest, confirm `target\release\gev.exe` is this
build; note its size against 9,412,832 B (the A8h
baseline — the Windows-side delta for the ToolHelp
code). In every scenario run any `gev -c "…"` and
read the progress line; stdout stays the bare
command.

| # | Scenario | Expected progress line |
|---|---|---|
| 1 | pwsh → enter `bash` (Git Bash) → `gev -c` | `(bash, from parent shell)` — env still carries the pwsh footprint; the parent overrules it |
| 2 | Git Bash → enter `pwsh` → `gev -c` | `(PowerShell 7, from parent shell)` — env says bash; the parent overrules it |
| 3 | Independent Git Bash → `gev -c` | `(bash, from parent shell)` — the case that fell back to 5.1 before this follow-up |
| 4 | Independent PowerShell 7 → `gev -c` | `(PowerShell 7, from parent shell)` |
| 5 | Independent Windows PowerShell 5.1 → `gev -c` | `(Windows PowerShell 5.1, from parent shell)` |
| 6 | Independent CMD → `gev -c` | `(cmd, from parent shell)` |

And in any scenario, `--shell <name>` still wins
over the parent, and a `-c` from a non-shell parent
(an IDE's run button, a script host) falls through
to env detection exactly as before.

## Follow-up 2 (2026-12-08): the command is copied to the clipboard (OSC 52)

Jojo asked for the generated command at his cursor;
shell integration was judged too messy to set up, and
he chose instead: the `-c` result is automatically
copied to the clipboard. The mechanism is **OSC 52** —
the same mechanism the editor already uses for its
panel and edit-selection copies — so this reuses an
established in-product precedent, adds no
dependencies, and needs no shell setup.

**As built** (gev-cli only; commit `62d4fff`):

- After a successful `-c`, gev emits the OSC 52
  sequence carrying the **final cleaned command** —
  the exact text printed to stdout, minus the
  trailing newline — so the clipboard holds the
  command, ready to paste at the prompt. The
  framing matches the editor's byte for byte:
  `ESC ] 52 ; c ; <base64> BEL`. The encoder is a
  small duplicate of the editor's
  (`tui/src/clipboard.rs`): gev-cli does not depend
  on the editor crate (the lightweight boundary),
  and gev-ai hosts no such helper — stated plainly
  rather than hidden.
- **Gating:** the copy happens only when the prompt
  seam is the real terminal (`Prompt::is_terminal`,
  the seam the model picker already gates on). The
  sequence is emitted on the **stderr side** through
  a new seam method (`Prompt::clipboard_sequence`;
  the real terminal writes it verbatim, no newline
  added), so stdout stays the pure command text even
  on a terminal. Off a terminal — a pipe, a file
  redirect, captured test output — no sequence is
  emitted, no note is printed, and the run is
  byte-identical to before this follow-up.
- The completion note **`gev: copied to clipboard`**
  (stderr, after the progress line) appears only
  when the sequence was actually emitted.
- **Scope: `-c` only.** Ask, document and model
  flows copy nothing — an answer clobbering the
  clipboard unasked is a different product decision,
  not this one. The never-executes and fence-strip
  behaviour is unchanged.
- **Graceful degradation:** OSC 52 is
  fire-and-forget — the terminal gives no
  acknowledgement, so the note reports the hand-off,
  never a confirmed read-back. A terminal that
  ignores OSC 52 (some gate it behind a setting)
  simply keeps the pre-follow-up behaviour: the
  command is still on stdout, nothing breaks.

**Tests** (3 new, all gev-cli; no existing pin
changed — the ScriptedPrompt seam gained a terminal
flag whose default preserves every prior scripted
behaviour):

- `osc52_sequence_matches_the_editor_framing` —
  the editor's own vectors (`fn`, empty), both
  base64 paddings (one `=`, two `==`), and a UTF-8
  command riding as its bytes.
- `command_clipboard_copy_is_emitted_iff_terminal` —
  the seam pin: over a terminal seam the sequence
  (of exactly the cleaned text) is recorded on the
  diagnostics capture with the note; off a terminal,
  neither.
- `no_clipboard_sequence_reaches_captured_output`
  (binary) — plain and piped captured runs: stdout
  byte-identical to the bare command, no
  `\x1b]52;` anywhere in stderr, no copy note. The
  terminal-positive case cannot run in this harness
  (no PTY); it is Jojo's manual check (item 9).

**Counts and size (follow-up 2):** grand total
**1257 Linux** (rrg 259, gev-ai 307, gev-editor 551,
gev-cli **140**: unit 85, cli_ask 11, cli_command 11,
cli_delegate 9, cli_model 4, cli_pipes 17,
cli_setup 3) — +3 over the follow-up baseline
(1254). Expected Windows total: **1252** (the
standing −5 delta: −3 in gev-ai's lib, 2 Linux-only
live parent tests; the 3 new tests are
platform-independent). Goldens untouched. gev
release: **9,418,512 B** — **+1,768 B measured**
over the parent-detection follow-up (9,416,744 B).

### Jojo's manual check (follow-up 2)

9. **Clipboard copy:** in Windows Terminal (pwsh),
   run any `gev -c "…"`: the progress line runs,
   then `gev: copied to clipboard`; press **Ctrl+V**
   at the prompt — the bare command pastes in,
   unexecuted, ready to edit or run. Then the pipe
   case: `gev -c "…" | Set-Clipboard` (or any pipe)
   — stdout carries only the command, no copy note
   appears, and nothing but the piped text reaches
   the clipboard from gev's side.

## Follow-up 3 (2026-12-08): on Windows the copy uses the clipboard API

Jojo's live report on follow-up 2: the copy worked in
Windows Terminal (pwsh) but **not in Git Bash** — gev
printed `gev: copied to clipboard`, yet the clipboard
was unchanged. The cause is the mechanism, not the
terminal's paste shortcut: mintty gates remote
clipboard writes behind its own setting (default
off), and OSC 52 is fire-and-forget, so gev emitted
the sequence and had no way to know the terminal
declined it. Jojo's ruling: fix it properly — on
Windows use the Win32 clipboard API; the note must
only claim `copied` when the copy actually
succeeded.

**As built** (gev-cli only; commit `99a161f`):

- The prompt seam changed shape: `Prompt::
  clipboard_sequence` (emit bytes, no outcome) is
  replaced by `Prompt::copy_to_clipboard(text) ->
  bool` (perform the copy, report the outcome). The
  default attempts nothing and reports failure, so a
  seam that does not model a terminal can never
  claim a copy; the real terminal dispatches to one
  platform function (`platform_clipboard_copy`, cfg
  variants — the parent-detection shape).
- **Windows:** `OpenClipboard` → `EmptyClipboard` →
  `SetClipboardData(CF_UNICODETEXT)` with the cleaned
  command as UTF-16 + terminating NUL in one
  moveable global block (`GlobalAlloc(GMEM_MOVEABLE)`
  / `GlobalLock` / copy / `GlobalUnlock`), `Close
  Clipboard` on every path. Ownership follows the API
  contract: a successful `SetClipboardData` transfers
  the block to the system (never freed by gev); a
  failed one leaves it gev's to free. `OpenClipboard`
  fails while another process holds the clipboard
  open, so the open carries a **small bounded
  retry — 5 attempts, 50 ms apart** — and gives up
  honestly after it. Bindings via the **already-locked
  windows-sys 0.61.2**: two features added
  (`Win32_System_DataExchange`, `Win32_System_
  Memory`) to the `cfg(windows)` entry the parent
  follow-up created — **no new crate**, and
  `Cargo.lock` is untouched. (Two surface corrections
  the compile check caught: in 0.61.2 `GlobalFree`
  lives in `Win32::Foundation`, not `System::Memory`;
  and `CF_UNICODETEXT` is typed under Ole as a u16
  while `SetClipboardData` takes the plain u32 — the
  value, 13, is named locally rather than pulling the
  Ole surface for one constant.)
- **Honest notes:** `gev: copied to clipboard`
  prints **only** when the seam reports success. On
  failure (after the retry) the note is distinct —
  `gev: could not copy to clipboard — the command is
  printed above` — and the run still **exits 0**:
  the command was generated and printed; the copy is
  an adjunct. The success claim from the mintty run
  is now impossible on Windows.
- **Gating unchanged:** the copy is attempted only
  over the real terminal (`Prompt::is_terminal`).
  Piped/redirected/captured runs attempt nothing,
  emit nothing, and are byte-identical to before.
- **Non-Windows is unchanged from follow-up 2:**
  the OSC 52 sequence on stderr remains the
  mechanism (it is the native convention there),
  byte-identical framing included. The seam's
  success there means the sequence was *emitted* —
  OSC 52 has no acknowledgement — so **the success
  semantics differ by platform: confirmed on
  Windows, emitted elsewhere.** Stated plainly, as
  built. The Windows OSC 52 emission is gone (no
  double mechanism): the encoder and its framing
  pin now compile only where OSC 52 is the
  mechanism (`#[cfg(not(windows))]`).

**Tests** (gev-cli: 1 adapted, 1 new; the binary pin
unchanged):

- `command_clipboard_copy_is_attempted_iff_terminal`
  — the follow-up-2 seam pin, **adapted and
  renamed** (was `…_is_emitted_iff_terminal`): over
  a terminal seam the copy is attempted with exactly
  the cleaned text and a successful copy earns the
  success note; off a terminal, no attempt and no
  note of either kind.
- `command_clipboard_copy_never_claims_a_failed_copy`
  — **new**: the scripted seam reports failure; the
  attempt was still made, the note is the distinct
  failure wording, and the string `gev: copied to
  clipboard` never appears.
- `osc52_sequence_matches_the_editor_framing` —
  unchanged assertions, now `#[cfg(not(windows))]`
  (the framing exists only where the mechanism
  does).
- `no_clipboard_sequence_reaches_captured_output`
  (binary) — **unchanged**: captured output is not a
  terminal, so on every platform nothing is
  attempted and neither note appears.

Windows-side verification here: the two production
`cfg(windows)` functions, extracted verbatim,
compile-check clean for `x86_64-pc-windows-msvc`
against windows-sys 0.61.2 with the manifest's
feature set (a full-crate local check is blocked by
`cc-rs` needing MSVC's `lib.exe`, absent on this VM
— the same wall as the parent follow-up). CI run
48090920218 (the `99a161f` push): **success on
windows-latest and ubuntu-latest** — the windows job
builds and tests the full crate including the API
code. Windows *runtime* behaviour is Jojo's manual
matrix below.

**Counts and size (follow-up 3):** grand total
**1258 Linux** (rrg 259, gev-ai 307, gev-editor 551,
gev-cli **141**: unit 86, cli_ask 11, cli_command 11,
cli_delegate 9, cli_model 4, cli_pipes 17,
cli_setup 3) — +1 over follow-up 2 (the new failure
pin; the adapted pin is a rename in place).
Expected Windows total: **1252** — unchanged from
follow-up 2, by composition: +1 for the
platform-independent failure pin, −1 because the
OSC 52 framing pin now compiles only off Windows
(the Linux↔Windows delta becomes −6: −3 in gev-ai's
lib, 2 Linux-only live parent tests, 1 framing
pin). Goldens untouched. gev release (Linux):
**9,418,296 B** — **−216 B measured** against
follow-up 2 (9,418,512 B): the Linux binary carries
none of the API code (the seam reshaping is all that
lands there), so the delta is a rounding-level
shrink; the Windows binary carries the API path
instead, and its delta is Jojo's to measure in the
matrix below.

### Jojo's manual checks (follow-up 3)

10. **Git Bash, untouched mintty settings** (the
    follow-up-2 failure): in an independent Git Bash,
    run any `gev -c "…"`: the progress line runs,
    then `gev: copied to clipboard`; press
    **Shift+Insert** at the prompt — the bare command
    pastes in. No mintty option needs changing; the
    API path never asks the terminal's permission.
11. **Windows Terminal (pwsh)** — check 9 again: the
    copy still works, now via the API rather than
    the sequence; **Ctrl+V** pastes the bare command.
12. **Clipboard-busy failure, if you can stage one:**
    hold the clipboard open (a clipboard manager, or
    a screenshot tool mid-capture) and run
    `gev -c "…"`: expect the command on stdout, the
    note `gev: could not copy to clipboard — the
    command is printed above`, exit code 0 — and
    never the success claim. (The retry absorbs
    momentary contention, so a holder that releases
    within ~200 ms will still copy successfully —
    that is the retry working, not a miss.)

## Follow-up 4 (2026-12-08): the cleaner strips think blocks; empty is an error

Source: Hana's A8h reference (a code-level study of
aichat and llm/llm-cmd, sent to Ether by email and
mapped onto gev) — its account of aichat's reply
cleaner carried two details the shipped `-c` cleaner
lacked. Jojo evaluated the reference against the
shipped approach and adopted exactly these two; the
rest of the reference is either already implemented,
already decided the other way by Jojo, or later-scope
material. Both changes are gev-cli only, in the one
cleaner seam (`clean_command_output` and the tail of
`command_with_prompt`, now `emit_command`).

- **Think-tag stripping.** Before anything else, the
  cleaner removes think blocks — the reasoning some
  models leak into the reply text itself. The tag
  set is `think` and `thinking`, matched ASCII
  case-insensitively, hand-rolled byte scanning (no
  regex crate, per the codebase's style; the tag
  syntax is pure ASCII, so byte scanning cannot
  split a UTF-8 character). A paired block goes
  whole, fences and all; either spelling's close tag
  ends a block. An UNCLOSED tag takes the rest of
  the reply with it — a reply that opens a think
  block and never leaves it is all reasoning, no
  command. A self-closing `<think/>` loses only the
  tag. The recorded naivety stands (the cleaner is
  defensive, as at A8h): a command whose literal
  text contains a think tag loses everything from
  that tag on.
- **Empty is an error.** The pinned order of
  operations is: strip think blocks → trim → strip
  one surrounding fence (the existing step) → trim →
  empty check. A reply that cleans down to nothing
  — empty, whitespace only, fence only, or think
  blocks only — is now a **named generation
  failure**: stderr `gev: the model returned no
  command`, exit 1, nothing on stdout, and no
  clipboard attempt or copy note of either kind.
  **Before/after:** at follow-up 3 (`e3c892d`) such
  a reply printed a bare newline to stdout,
  attempted the clipboard copy of the empty string
  over a terminal (with its success or failure
  note), and exited 0 — a run indistinguishable
  from a real generation that happened to be
  blank. Now it fails in plain words and touches
  nothing.

**Tests (+4, all platform-independent):** the
cleaner pin `command_output_cleaning_strips_think_blocks`
(paired block before the command; multiline and
`<thinking>` and upper-case forms; a fence inside the
block going with it; a fenced command after a block
still losing its fence — the order pin; unclosed tag
with and without a surviving command before it;
think-only / empty / whitespace-only / fence-only
replies cleaning to empty; lookalike tag names and a
stray close tag left verbatim); the seam pin
`command_with_no_command_fails_without_touching_the_clipboard`
(think-only and whitespace-only replies over a
terminal ScriptedPrompt: exit 1, the named note, zero
recorded copies, no copy note of either kind — stdout
empty by construction, since `emit_command` returns
before the write); and two binary pins in
cli_command (`a_thinking_reply_prints_only_the_command`,
`a_think_only_reply_is_a_named_failure` — exit 1,
stdout byte-empty, the named note, no copy claim).
Existing pins untouched and green, including the
fence pin the new order runs ahead of.

CI run 48094506324 (the `131db1d` push): **success on
windows-latest and ubuntu-latest** (only annotation:
the known cosmetic Node-20 deprecation notice).

**Counts and size (follow-up 4):** grand total
**1262 Linux** (rrg 259, gev-ai 307, gev-editor 551,
gev-cli **145**: unit 88, cli_ask 11, cli_command 13,
cli_delegate 9, cli_model 4, cli_pipes 17,
cli_setup 3) — +4 over follow-up 3, all in gev-cli.
Expected Windows total: **1256** (+4 by composition —
every new pin is platform-independent, so the
Linux↔Windows delta stays −6). Goldens untouched.
gev release (Linux): **9,420,728 B** — **+2,432 B**
over follow-up 3 (9,418,296 B), the stripper and the
failure branch.

No new manual checks: the failure needs a model that
answers a `-c` instruction with reasoning only,
which cannot be staged on demand; the pins above are
the proof. If it ever happens live, the expected
shape is the progress line, then
`gev: the model returned no command`, exit 1, and an
unchanged clipboard.

## Jojo's manual subset (Windows)

Aligned with `~/workspace/rrg-a8h-verification-checklist.md`:

0. **Ritual:** `git pull`, rebuild the `cli/` manifest,
   confirm `target\release\gev.exe` is this build.
1. From your pwsh terminal in `~\scripts\rrg`:
   `gev -c "show the 5 most recent commits with their dates"`
   — the progress line names **PowerShell 7**; from a
   Windows PowerShell 5.1 window the same command names
   **Windows PowerShell 5.1**. (Basis note: at A8h
   this resolved by env detection; after the
   parent-process follow-up an independent terminal
   resolves via the parent layer — `(…, from parent
   shell)` — and the follow-up's six-scenario matrix
   above is the current verification for shell
   choice.) Stdout is exactly one command; run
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
