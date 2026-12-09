# A8b Recovery — first-run authentication and setup for `gev`

Baseline: `windows-w5-verify` @ `d06567b` (A8a.1, accepted —
Jojo's hands-on Windows run passed against his real
configuration). Checkpoint tip: see the staging commit on
`windows-w5-verify` / `wip/a8b-checkpoint`.
A8c NOT begun — this checkpoint stops for Jojo's review +
Windows verification, including his clean-home manual run.

## What landed

The lightweight `gev` is now usable from a completely
clean configuration home. The ask route runs the
provider-driven setup dialogue FIRST when configuration
is absent or the selected provider lacks a usable
credential, then answers the original question in the
SAME invocation. The dialogue is the editor's A6g setup
semantics in terminal form, over the same gev-ai
operations the panel drives — `manage::setup_credential`,
`manage::add_provider`, `manage::generate_credential_id`,
gevcard's consent contract, the shared AI state
transaction for the model pick. No authentication or
provider-management logic is duplicated in the CLI; its
own code is the presentation seam (prompts) and the
flow's ordering.

### The flow, as built

`prepare()` (in `cli/src/main.rs`) runs before every turn:

1. **No `ai.toml`, terminal attached** → first-run
   provider creation: press Enter for the default
   (the shipped template: Stored OpenRouter,
   credential `openrouter-main`, via
   `client::ensure_template_at`), or type `custom`
   and answer two more prompts (name, base URL) —
   the custom provider is added and selected through
   `manage::add_provider` with a generated credential
   id and Stored auth, exactly the editor's add
   semantics. Cancel at any prompt creates nothing.
2. **Checked slice load** — now gev-ai's public
   `aistate::load_from_path_checked` (see below);
   unreliable state refuses before any resolution.
3. **Resolution** through the one snapshot assembly
   (`resolve_for_use`); a blocked selection refuses
   as before, zero requests.
4. **The provider-driven key gate**: the resolved
   key is classified through `client::resolve_key_live`.
   Only a genuinely ABSENT stored credential prompts —
   absence in the editor's exact sense: `CredentialAbsent`,
   or `StoreUnavailable` with no backend chosen yet
   (`installed_store` → `Ok(None)` under `storage =
   "auto"` with no persisted pointer; the A6g follow-up-2
   rule, mirrored deliberately). Every other class
   reports as itself and never re-prompts: store
   unavailable (with a store installed), denied,
   cancelled, integrity, origin mismatch, insecure
   destination. An Env provider whose variable is
   unset refuses with the editor's wording in
   substance (set the variable, or switch the provider
   to stored in gev-editor) — never a silent
   conversion. A None provider never prompts.
5. **The key prompt**: masked entry (see the
   dependency decision), then `store_key_with_consent`
   — the CLI form of the editor's shared `ai_store_key`
   step: control-character validation, envelope
   construction under the endpoint-origin binding,
   `setup_credential` with consent **Withheld** first;
   only a `PlaintextNotApproved` refusal asks the
   terminal consent question (the plaintext fact
   stated first), and only its own `y` retries with
   **Approved**. Declining stores nothing and refuses:
   the provider stays configured-but-unauthenticated.
   A Partial landing (credential stored, pointer
   write failed) is announced as itself and proceeds
   to a fresh re-resolution, which decides.
6. **The model step** (resolved model empty):
   automatic discovery (`list_models_stored` for
   Stored, `list_models` otherwise) → an interactive
   numbered pick; discovery failure or an empty list
   falls back to manual model entry; skipping or a
   non-terminal invocation refuses with the NoModel
   class and its remedy. The pick persists through
   `aistate::transact_state` (`SetAiModel`) — the
   shared transaction, so the editor sees the same
   remembered model.
7. The question proceeds on the A8a.1 turn path,
   unchanged: buffered Final-only stdout, diagnostics
   on stderr, exit codes 0/1/2.

**Non-interactive stdin** (piped/redirected, not a
TTY): no prompt ever runs and no key is ever read.
First-run refuses ("First-run setup needs a
terminal…"), a missing credential refuses with its
class + the terminal remedy, both exit 1 with zero
network requests and nothing created. Interactivity
is `stdin.is_terminal() && stderr.is_terminal()`
(prompts live on stderr; stdout is the answer).

### The exact clean-home dialogue (default provider)

```
$ gev "what is a tree-sitter grammar?"
gev: no provider is configured yet — let's set one up.
Provider — press Enter for OpenRouter (the default), or type 'custom' for your own endpoint:
gev: created the default AI configuration (…/.config/gev/ai.toml — provider: OpenRouter, stored key).
gev: OpenRouter needs an API key before it can answer.
API key (input hidden):
gev: key stored (credential openrouter-main, in the keyring).
gev: asking OpenRouter (…)…
<the answer, on stdout>
```

With a Custom provider the middle becomes the name /
base-URL prompts, `gev: provider <name> added and
selected.`, then the same key prompt; after the store,
discovery runs because a custom provider starts with
no model: `gev: provider <name> has no model yet —
fetching its model list…`, the numbered list, `pick a
model [1-N, or Enter to skip]:`, and `gev: model <id>
remembered for <name>.` before the answer. If the
resolved backend is the plaintext file backend, the
consent question appears between the key entry and
the store line, with the plaintext fact stated first.

## The dependency decision (plan B3), exercised

**Decision: `crossterm = "=0.29.0"` in gev-cli** — the
editor's existing pin, the version the tui package
already builds against. Basis (the plan's B3
recommendation, approved as part of Revision 2 with
the decision deferred to this checkpoint): std has
no terminal echo control on either platform, and the
masked key prompt is the one place echo control is
required. Scope of use, pinned by reading the code:
a raw-mode guard around the secret prompt only —
`enable_raw_mode` / `event::read` / `disable_raw_mode`
in `read_secret_key`; no event loop, no rendering,
no other crossterm call in the package. Measured
cost: the `gev` release binary is **9,077,512 bytes**,
**+300,432 bytes** over A8a.1's 8,777,080 (same
machine, same method: fresh `cargo build --release`
in `cli/`). The resolved closure gains crossterm and
its platform subtrees; the boundary consequence is
recorded under CI below.

## The checked loader (the A8a.1 named fix)

`gev_ai::aistate::load_from_path_checked` is the
public, document-level checked read the A8a.1 record
named: absent file = the empty slice is the truth;
UTF-8 + parseable TOML = the tolerant per-field
slice; I/O failure, invalid UTF-8, or an unparseable
document = `Err(reason)`. It is the same taxonomy
the editor's panel applies in its private
`read_ai_slice_checked` (A7f.2 S3). The CLI's ask
and setup paths both use the public loader (the
A8a.1 local mirror in `cli/src/main.rs` is deleted).
**The editor keeps its existing private
implementation** — no `tui/` file changes in this
checkpoint, so the editor's behaviour is unchanged
by construction and the AI PTY smoke is cited, not
re-run: 67/67 at the A8a.0/A8a.1 line, against a
binary whose sources this checkpoint does not touch
(`git status` for the checkpoint shows no `tui/`
path). One pin added in gev-ai:
`a8b_checked_load_distinguishes_absent_valid_and_unreliable`.

## Interoperability (automated, both directions)

- **CLI → editor surface** (`a8b_cli_setup_is_usable_by_the_editor_surface`,
  in-process): a Custom provider + credential set up
  through the CLI flow in a temp home is resolved
  (`resolve_for_use` over a fresh checked load) and
  ANSWERED through the editor-side Session surface
  (the A6h host shape) against the same home — same
  bytes, no translation, both hosts' chat requests
  carrying the one stored credential at the stub.
- **Editor → CLI** (`an_editor_staged_home_is_asked_against_without_further_setup`,
  binary-level): a provider + credential staged
  through `manage` (the editor's operations) is
  asked against by the real binary with no further
  setup and no prompt.
- The first-run custom test additionally pins that
  the CLI's setup writes are ordinary management
  writes: the provider in `ai.toml`, the selection
  and model pick in `state.toml`, readable by
  `AiProviders::load_from` / `aistate::load_from_path`
  exactly as the editor reads them.

## Tests (all new tests named)

gev-cli unit (in `src/main.rs`, scripted Prompt +
temp home + blocking stub): `a8b_first_run_custom_provider_completes_and_answers`,
`a8b_first_run_default_provider_prepares_without_network`
(the default path stops at prepare by design — its
send would reach the real OpenRouter endpoint),
`a8b_consent_withheld_stores_nothing`,
`a8b_consent_approved_stores_and_answers`,
`a8b_discovery_failure_falls_back_to_manual_model_entry`,
`a8b_missing_credential_prompts_on_a_later_run`
(including the second, prompt-free run),
`a8b_non_interactive_setup_is_refused_without_requests`,
`a8b_cli_setup_is_usable_by_the_editor_surface`.

gev-cli binary (`tests/cli_setup.rs`):
`a_clean_home_without_a_terminal_refuses_setup`,
`a_missing_credential_without_a_terminal_refuses_with_zero_requests`,
`an_editor_staged_home_is_asked_against_without_further_setup`.

gev-ai lib: `a8b_checked_load_distinguishes_absent_valid_and_unreliable`.

## Counts (Linux, decomposed)

- root (rrg): **259** — unchanged
- tui (gev-editor): lib 516, bin 7, integration 18 = **541** — unchanged, no file touched
- ai (gev-ai): lib **278** (+1 checked-loader pin), integration 21 = **299**
- cli (gev-cli): bin unit **18** (9 + 8 flow + 1 help pin, see the correction below), integration **10** (7 + 3) = **28**
- **Grand total 1127** (1114 + 13 named additions)

Expected Windows grand total **1124**: the established
−3 platform delta lives in gev-ai's lib; every A8b
addition is platform-neutral by construction
(blocking sockets, temp homes, scripted prompts).

`cargo check --all-targets` is clean in every
package with the baseline warning set (the one
pre-existing `unused_mut` in gev-ai's manage tests).
Goldens untouched.

## CI

The workflow's gev-cli boundary step is updated in
its own commit: crossterm is removed from gev-cli's
forbidden pattern and the header comment records
why — crossterm is gev-cli's one approved terminal
dependency (masked entry only, plan B3), the
allowlist's single named exception. Every other
forbidden name (rrg, the gev editor package,
ratatui, syntect, tree-sitter) still fails the step,
and the step still fails if `cargo tree` itself
fails (`set -euo pipefail`, no masking). gev-ai's
boundary is unchanged — crossterm remains forbidden
there. Verified locally both ways: crossterm IS in
gev-cli's resolved tree (1 line) and the corrected
grep finds no forbidden crate in either tree.

## Jojo's clean-home manual run (the gate)

Do NOT touch the real home: the config home follows
the `HOME` variable first (the shared `paths` chain),
so a scratch home is one environment variable. In a
NEW PowerShell window:

```powershell
# from the repo root (since the A8c follow-up all packages
# share the root target dir — see A8C-RECOVERY.md)
cargo build --release --manifest-path cli\Cargo.toml
$env:HOME = "$env:TEMP\gev-a8b-scratch"
New-Item -ItemType Directory -Force "$env:HOME" | Out-Null
.\target\release\gev.exe "what is the capital of France?"
# → the setup dialogue (provider, masked key, consent
#   if the file backend applies, model pick if needed),
#   then the answer — all in this one invocation.
.\target\release\gev.exe "and what is the capital of Japan?"
# → no prompts this time; the stored credential answers.
```

Then close that window (or `$env:HOME = $env:USERPROFILE`)
and run the same question against the real home to
confirm nothing about it changed. To discard the
scratch home afterwards: `Remove-Item -Recurse "$env:TEMP\gev-a8b-scratch"`.

## Jojo's correction: the `--help` page is terse

Applied during this checkpoint, after staging: the
`--help` output was too verbose. Two removals —
(1) the `gev -- "question"` line is gone from the
help entirely (a help-text removal only: the `--`
delimiter behaviour itself stays implemented and
tested, as the delimiter-bypass tests pin; it is
simply not documented in `--help`), and (2) all
explanatory paragraphs and per-form descriptions
are removed: the help is now a conventional terse
usage block — the command lines with short labels
and the exit-codes line. A new pin,
`help_is_terse_and_does_not_advertise_the_delimiter`,
asserts the form (no `gev -- ` line, no
descriptions, ≤ 10 lines). Counts: gev-cli bin unit
17 → **18**, grand total 1126 → **1127**, expected
Windows **1124**. The path-like rejection's stderr
hint still names the delimiter — that is an error
remedy, not help text, and is unchanged.

## Jojo's correction 2: the `--` delimiter mechanism is removed

Applied after the correction above, as its own
commit on this branch: Jojo's final decision is
that the `--` delimiter mechanism is removed from
gev-cli ENTIRELY — the routing special-case, the
`question_after_delimiter` helper, its tests and
its pins. There is no bypass or override for the
path-like guard anymore: with `gev open <path>`
for the editor and `gev "question"` for the AI
there is no routing ambiguity for a bypass to
resolve. Resulting behaviour, pinned by the new
unit test `the_delimiter_is_not_special`: a `--`
first token falls under the ordinary unknown-flag
handling — `gev: unknown flag -- (see
`gev --help`)`, exit 2 — alone or followed by
anything, before any config load or network.

The path-like typo guard is retained EXACTLY as
it stood: a single path-like token (or the
two-path-token shape) exits 2 with the `gev open
<path>` hint before any config load or network —
it is a typo guard against a mistyped path
becoming a paid API request, not a routing
ambiguity. Its rejection hint no longer mentions
the delimiter (there is none to mention). The
full guard matrix passes unchanged (zero stub
requests on every rejection). The
`there_is_no_ask_verb` pin stands.

Tests removed, by name: the binary-level
`the_delimiter_bypasses_the_path_shape_check`
(cli/tests/cli_ask.rs) and the unit
`the_delimiter_takes_the_question_verbatim`
(replaced by `the_delimiter_is_not_special`,
above — a rename-in-place for counting purposes:
bin unit count unchanged at 18). Net change:
gev-cli integration 7 → **6** in cli_ask (the
cli package total 28 → **27**), grand total
1127 → **1126**, expected Windows 1124 →
**1123**. No other package was touched.

## Explicitly NOT in this checkpoint

`open`/`new` delegation (A8c); W2 send-time freshness
(A8d); the `config` surface (A8e — a missing key is
still repairable only via the prompt or gev-editor);
pipes as question input, `--file`, invocation-local
`--provider`/`--model` (A8f); research-logging parity
(A8g). No `tui/` file changed; no gev-ai surface
changed beyond the additive checked loader.

## Jojo's follow-up: no logging by default, a dedicated CLI prompt

Three directives from Jojo, landed on this line
after correction 2 (baseline `bc1c021`), to be
verified together with A8b:

1. **No logging by default; logging is the
   `--log` flag.** Before this follow-up the CLI
   never attached a logger at all — which also
   meant the A8g "research-logging parity" item
   had no CLI surface. Now the routing takes one
   flag: `gev --log "question"` (leading position
   only; `--log` alone, a second flag, or a
   `--log` anywhere else is a usage error, and the
   path-like guard applies to the question after
   it unchanged). With `--log`, `run_turn` attaches
   the engine logger exactly as the editor's
   `ai_log_ensure` does: the directory resolves
   through `ailog::resolve_log_dir` (the
   `GEV_AI_LOG_DIR` env var beats `ai.toml`'s
   `log_dir`, whose value `prepare` now returns
   from the resolved provider set), `AiLogger::
   create` makes the session directory, the
   resolved key is handed over for scrubbing,
   `session_start` is recorded (the CLI's own
   field set: host `gev-cli`, no file block — the
   CLI is document-free), and the logger is
   attached; the Session then writes the turn and
   request records itself, and `session_end`
   lands on drop. With no directory configured the
   flag notes that on stderr and asks unlogged —
   the editor's behaviour (logging simply stays
   off), announced because the user asked by name.
   Without `--log` no logger exists and no log
   file is ever created. One manifest consequence,
   named deliberately: `session_start` takes a
   `serde_json::Value`, so gev-cli now names
   `serde_json = "=1.0.154"` (gev-ai's exact pin)
   directly. serde_json was already in gev-ai's
   resolved closure at that pin, so the resolved
   tree gains **no crate** — only the CLI's right
   to name the type.
2. **A dedicated CLI system prompt — empty for
   now.** The CLI no longer passes
   `context::system_content` anywhere (its one
   call is deleted, and the messages it hands the
   session are the user question alone). The
   finding that shaped the implementation: the
   wire system message is built inside the
   Session's dispatch from `system_content(&cfg)`
   — the host's passed system entry never reached
   the wire — so a call-site-only change could
   not have made the prompt the CLI's own.
   gev-ai therefore gains ONE additive surface:
   `Session::set_system_prompt(String)` (with the
   `system_prompt` field). A host that sets it
   dispatches with its content verbatim; a host
   that never sets it — the editor, permanently —
   dispatches with `system_content(&cfg)` exactly
   as before. `system_content` itself is
   byte-identical (untouched file region, pins
   below), and the CLI sets the prompt to
   `CLI_SYSTEM_PROMPT` — a named constant in
   gev-cli, empty by Jojo's directive. This
   supersedes the parked brief
   `~/workspace/rrg-cli-system-prompt-brief.md`
   (which proposed a host-selected document-free
   core inside gev-ai): Jojo chose the simpler
   CLI-owned blank prompt; the brief is recorded
   as superseded by this directive, and the
   editor's cores did not move.
3. **Regression tests, all binary- or
   wire-level** (gev-cli; the stub now records
   request bodies verbatim, under the same
   blocking discipline):
   - `a_default_ask_writes_no_log_files` — with
     `GEV_AI_LOG_DIR` configured into the fixture
     home, a default ask answers and the log base
     is never created; a recursive walk of the
     home finds no log artifact (an artifact in
     the engine logger's terms: a session
     directory holding `events.jsonl` / a
     `payloads/` directory).
   - `the_log_flag_writes_the_research_log` —
     the same home WITH `--log`: exactly one
     session's `events.jsonl` under the log base,
     its `payloads/` beside it, the records
     `session_start`, `turn_start`,
     `request_start`, `request_end`, `turn_end`
     all present, and the stored credential
     scrubbed from the log text.
   - `separate_invocations_do_not_share_
     conversation_history` — two gev processes,
     one stub: the second request's body contains
     its own question and no trace of the first
     question or the first answer; each
     invocation is a fresh Session.
   - `the_wire_carries_the_cli_system_prompt_
     not_the_editors` — the request body holds no
     "code-outline viewer" text and no NEED
     protocol text, and its system message is
     `{"content":"","role":"system"}` — empty.
   - `the_log_flag_needs_a_question_and_keeps_
     the_guard` (unit) — the routing pins above.
   Editor-unchanged evidence: the full gev-ai
   suite (lib 278 — incl.
   `context::tests::system_content_layers_
   extra_before_core` and the ailog tests — plus
   integration 21, incl. ai_session 5/5 with its
   byte-pinned bodies) and the full editor suite
   (541) pass unchanged, and **zero `tui/` files
   changed** in this follow-up.

Counts: gev-cli unit 18 → **19** (+1), cli_ask
6 → **10** (+4), cli_setup 3; gev-cli total
27 → **32**. gev-ai 299, gev-editor 541, root
259 — all unchanged. Grand total 1126 →
**1131** (Linux); expected Windows 1123 →
**1128**. Goldens untouched. gev release
**9,097,864 B** (A8b's 9,077,512 B + 20,352 B
measured: the logger path and the serde_json
linkage). The EXIT CODES line stays in `--help`
(Jojo: keep for now); the help stays terse, with
the one `--log` line added in the same style.
