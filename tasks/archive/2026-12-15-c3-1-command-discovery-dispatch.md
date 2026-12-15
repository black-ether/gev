# C3.1 — Command discovery and dispatch

- Outcome: done — implemented and taken through five independent evaluation rounds (E1–E4 not-yet, each closed by a targeted corrective round; E5 accept); **ACCEPTED by Jojo 2026-12-15 at implementation revision `0661fdc` following Hana's E5 accept (at `5cb44b2`); closed and archived (Closure section at the end of this file)**. Not merged to main.
- What changed: gev-editor's AI chat input gained local slash commands — a UI-independent registry module (`tui/src/commands.rs`: typed `CommandId`, canonical paths + optional aliases, deterministic case-insensitive ranked search, strict whole-token resolution) and panel integration (suggestions on a leading `/` in a single-token input, Up/Down/Tab/Enter/Esc, Esc dismissal with a literal-send route, unknown-command local notice, streaming gate) dispatching `/help`, `/model`, `/provider`, `/clear` into the existing operations. No new dependency, no gev-ai/daemon/config changes.
- How: three commits on `cli-daemon-g1` — contracts record (`683ab1d`), registry module + MAP.md (`65cb903`), panel integration + tests (`35bf779`); full untruncated gev-editor suite at `35bf779` with cargo's own exit code (below).
- Left over: nothing open. CI run 49489489112 at `0661fdc` completed **12/12 successful** (Hana's E5 record). Deferred observations from E1–E4 are preserved unbegun in the Closure section (including the exact-first and nested-path concerns, deferred to C3.2). One behavior note stands: at terminal heights where the panel has no transcript row (e.g. 30×6) suggestions render nowhere — the pre-existing degenerate case the switcher dropdown shares. No production aliases are registered (mechanism + tests only), per the brief's "optional". Not merged to main; C3.2 not begun.
- Binary size: gev-editor 56,304,312 → 56,316,272 bytes (release builds on this VM, before the first edit vs at `35bf779`; +11,960 bytes, no new dependency)

Agent: Ether (implementation, E1–E4 corrective rounds, closure); Hana (independent E1–E5 evaluations)
Started: 2026-12-15T10:48:00+08:00
Completed: 2026-12-15T10:57:29+08:00 (implementation); E1 evaluation 2026-12-15; E1 corrective round 2026-12-15T12:43:28+08:00; E2–E4 evaluations and corrective rounds 2026-12-15; E5 accept 2026-12-15; closure 2026-12-15T16:00:23+08:00
Status: done — accepted by Jojo 2026-12-15, closed and archived (Closure section at the end of this file). Not merged to main.

Verification record (at `35bf779`, after `git pull --ff-only` — already up to date):
- `cargo test --manifest-path tui/Cargo.toml` — exit 0, full output captured to a file: lib 631 passed / 0 failed (615 baseline + 9 registry + 7 panel), bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2, doc-tests 0.
- Targeted runs on the way: `cargo test --lib commands::` exit 0 (9 passed); `cargo test --lib c31_` exit 0 (7 passed).
- CI: run 49451038368 (workflow `test`, branch `cli-daemon-g1`, head `35bf779`) — submitted by the push, recorded from one `gh run list` check as queued; not polled.

Repository baseline: `cli-daemon-g1` @ `7b481a2` (C2 closure; C1 and C2 accepted and archived), clean working tree, verified at start.

## User prompt (verbatim)

# C3.1 — Command discovery and dispatch

Baseline: `cli-daemon-g1` at `7b481a2`, C1 and C2 accepted and archived.

## Objective

Introduce a lightweight, searchable slash-command interface in gev-editor's existing AI chat input.

This replaces the previously proposed BIOS-style configuration interface as the foundation for C3.

C3.1 establishes command discovery, completion and dispatch. It does not implement new configuration functionality.

## 1. Architecture

Create a small, UI-independent command module containing:

- Static command registry.
- Typed command identifiers.
- Canonical command paths and descriptions.
- Optional explicit aliases.
- Search and ranking.
- Exact command resolution.

Keep this module independent of Ratatui, editor state, provider transport and configuration persistence.

The editor integration owns rendering, input handling and dispatch into existing application operations.

Design the module for eventual reuse by gevh, but do not introduce a separate crate or integrate another frontend during C3.1.

Do not put command-palette UI machinery into gev-ai.

## 2. Discovery and matching

Typing `/` at the beginning of a single-line chat input opens command suggestions.

Filter suggestions immediately as the user types.

Support nested canonical paths, such as `/settings/ai/need`, so typing `/need` can discover a deeply nested command without navigating its hierarchy.

Use deterministic, case-insensitive search with the following ranking:

1. Exact canonical or alias match.
2. Canonical or alias prefix match.
3. Nested path-segment match.
4. Other substring matches, including descriptions.

Use stable ordering within each rank.

No fuzzy matching dependency or probabilistic ranking.

Search is permissive; execution is strict. Only a selected suggestion, an exact canonical command or an exact registered alias may execute. A partial search query must never silently execute an arbitrary match.

## 3. Interaction

- `/` opens suggestions.
- Up/Down moves the highlighted suggestion.
- Tab completes the highlighted canonical command.
- Enter executes the highlighted suggestion or exact command.
- Esc dismisses suggestions without executing or clearing the conversation.
- Editing the input refreshes the suggestions.
- No-match states are displayed clearly.
- Suggestions are scrollable or bounded by available terminal space.

Reuse existing input and dropdown mechanisms where appropriate. Avoid building a generic widget framework.

Normal chat input must remain unchanged.

A recognized local command never enters conversation history, triggers provider dispatch, consumes tokens or produces an AI turn record.

Unknown slash commands must not silently become provider requests. Provide a clear local notice and an explicit way to dismiss command mode and send the text literally.

Multiline text and ordinary messages containing slash characters must retain their existing behavior.

## 4. Initial commands

Inspect existing editor operations and register a minimal working set.

Candidate commands:

- `/help` — display available local commands.
- `/model` — open the existing model selector.
- `/provider` — open the existing provider selector.
- `/clear` — invoke the existing conversation-reset operation.

Use the existing handlers rather than duplicating their logic.

Preserve established conversation-lifetime profile binding and active-turn restrictions.

Do not register nonfunctional placeholder commands. Nested path support can be verified through registry tests until the settings commands are implemented in C3.2.

## 5. Verification

Retain deterministic tests covering:

- Exact command and alias resolution.
- Prefix, substring and nested-path discovery.
- Stable ranking and case-insensitive search.
- Empty queries and no-match behavior.
- Keyboard navigation, completion and dismissal.
- Local execution of each registered command.
- Zero provider requests for local commands.
- No local commands inserted into AI history.
- Normal chat input, multiline input and literal slash text.
- Existing dropdown and keyboard behavior.
- Conversation reset and profile-binding preservation.
- Small terminal dimensions and selection clamping.

Run the targeted tests and complete editor suite, capturing full output and Cargo's actual exit codes.

Submit cross-platform CI and stop at awaiting-evaluation for Hana.

## 6. Scope exclusions

- No settings panel — C3.2.
- No new configuration fields or persistence system.
- No keyboard rebinding — C3.3.
- No new appearance customization.
- No BIOS interface.
- No gev CLI slash-command mode.
- No gevh integration.
- No new crate or dependency unless justified by an actual requirement.
- No unrelated maintenance or refactoring.
- No merge into main.

Record a brief source assessment and implementation contracts before modifying production code. Proceed without a separate approval round unless a material architectural conflict is discovered.

Implement through Flowork and update MAP.md where appropriate.

## Source assessment (recorded before production changes)

- The AI chat input lives in `tui/src/app/ai_panel.rs` (`AiPanel::input`, one logical line; bracketed paste enters via `Model::handle_paste` in `tui/src/app.rs`, which converts newlines to spaces — the input never contains a newline). Keys route `Model::handle_key` → `AiPanel::handle_ai_key` when the panel is open; the switcher dropdown (`AiDropdown`/`DropMode`/`DropItem`), credential form, model-entry form and provider form each own keys while open, checked first in `handle_ai_key`.
- Existing operations to dispatch into, all in `ai_panel.rs`:
  - Model selector: `ai_toggle_model_dropdown()` (chip model segment twin; guards: refuses while streaming with the established status wording, notices when no provider is set up).
  - Provider selector: `ai_toggle_dropdown()` (Ctrl+P twin; refuses while streaming the same way). Both toggle, but at command dispatch the switcher dropdown is necessarily closed (it owns keys while open), so toggling opens.
  - Conversation reset: `clear_ai_conversation()` — drops session history (via `Session::reset`, cancelling any in-flight request), transcript, target, proposal, AND releases the conversation-lifetime profile binding (`bound_profile`, C1 E2/N1), `pending_override`, `resolved_cfg`, profile error and selection block. `/clear` dispatches into exactly this.
  - Help: no existing handler; rendered as a panel `AiEntry::Notice` built from the registry itself, so the listing cannot drift from the registry.
- Rendering: `render_ai_panel` draws transcript / preview / input; while the switcher dropdown is open it replaces the transcript area and windows its rows around the selection using `last_visible`. Command suggestions reuse that exact pattern (same area, same windowing), no new widget machinery.
- `AiPanel` is `#[derive(Default)]`; two new plain fields (`cmd_selected: usize`, `cmd_dismissed: bool`) need no construction changes.
- Tests: panel tests live in `tui/src/app/tests.rs` (15,230 lines) with a blocking recording HTTP stub (`ai_stub_recording` — dropped connections/requests are captured, "zero requests" is an assertion over the record), staged config homes (`a7f2_panel`, `ConfigHome`, `HOME_LOCK`), key simulation via `press(m, code)` → `Model::handle_key`, and `draw_text` over a ratatui `TestBackend` for small-terminal rendering. Registry tests can live in the new module itself.
- No material architectural conflict found: the brief's module fits as a new UI-independent file in the editor crate (`tui/src/commands.rs`), outside gev-ai, with no new dependency.

## Implementation contracts

1. **Module**: `tui/src/commands.rs` — no Ratatui, no editor state, no transport, no persistence. Contents:
   - `CommandId` (typed enum: `Help`, `Model`, `Provider`, `Clear`).
   - `CommandSpec { id, path, aliases, description }` — `path` is the canonical path WITH leading slash (`/help`); aliases are full tokens with leading slash.
   - `REGISTRY: &[CommandSpec]` — exactly the four production commands, in display order `/help`, `/model`, `/provider`, `/clear`. No aliases are registered in production (the mechanism exists and is test-covered; no alias was requested).
   - `search_in(specs, query) -> Vec<&CommandSpec>` and `resolve_in(specs, token) -> Option<CommandId>`, with `search`/`resolve` wrappers over `REGISTRY`. Taking the spec slice as a parameter lets tests exercise nested paths and aliases against a test-only registry without registering placeholders in production.
2. **Matching** (query = the input text after the leading `/`; all comparisons case-insensitive via lowercase):
   - Rank 1 exact: query equals a canonical path (sans slash) or an alias (sans slash).
   - Rank 2 prefix: canonical path or alias starts with the query. The empty query (input exactly `/`) prefix-matches everything, so `/` lists all commands in registry order.
   - Rank 3 nested path-segment: a proper suffix of the canonical path starting at a segment boundary starts with the query (covers both a single later segment, e.g. `need` in `settings/ai/need`, and a trailing multi-segment form, e.g. `ai/need`).
   - Rank 4 substring: canonical path, an alias, or the description contains the query.
   - Within a rank, registry order (stable). A spec appears once, at its best rank.
3. **Execution strictness**: `resolve` requires the WHOLE input token to equal a canonical path or alias (case-insensitively). A partial query never resolves.
4. **Command-mode shape**: command mode is active iff the input is a single whitespace-free token beginning with `/`. Anything else — empty input, text not starting with `/`, text containing whitespace (including pasted multiline text, whose newlines already became spaces), a `/` elsewhere — is ordinary chat input with unchanged behavior.
5. **Panel state**: `cmd_selected` (highlight index into the current suggestions) and `cmd_dismissed` (Esc pressed for the current input text). Suggestion visibility is derived: command-shaped input AND not dismissed. Any input edit (`ai_insert`/`ai_delete`, which also serve paste) resets `cmd_selected` to 0 and clears `cmd_dismissed` — editing refreshes/re-arms; cursor-only movement does neither.
6. **Keys while suggestions are visible** (handled in `handle_ai_key` after the switcher/form overlays, which keep precedence):
   - Up/Down move the highlight, clamped at both ends (consumed even with no matches, so the transcript does not scroll behind the no-match display).
   - Tab replaces the input with the highlighted suggestion's canonical path (cursor at end). With no matches, Tab does nothing.
   - Enter executes the highlighted suggestion; with no highlight available it falls back to exact resolution of the input.
   - Esc sets `cmd_dismissed`: suggestions hide, input and conversation untouched, nothing executes. A second Esc (suggestions already hidden) keeps its existing meaning (cancel stream / close panel).
7. **Enter while command-shaped** (not dismissed), regardless of suggestion visibility details:
   - A highlighted suggestion or an exact resolution executes.
   - No match / no resolution: a local notice — `unknown command "/xyz" — Esc dismisses command mode; with it dismissed, Enter sends the text as an ordinary message` — and nothing is sent. Input is preserved.
   - With `cmd_dismissed` set, Enter takes the ordinary send path: the literal text goes through `ai_send` unchanged. That is the explicit literal-send route.
8. **Dispatch** (`ai_execute_command`): the input is consumed (cleared, cursor 0) before dispatch. While a request is streaming, no command executes: a local notice names the restriction (mirroring the switcher dropdown's streaming refusal) and the input is kept. Otherwise:
   - `Help` → one `AiEntry::Notice` listing every registered command as `/path — description`, built from `REGISTRY`.
   - `Model` → `ai_toggle_model_dropdown()` (existing guards apply: no-provider notice, streaming status).
   - `Provider` → `ai_toggle_dropdown()` (existing guards apply).
   - `Clear` → `clear_ai_conversation()` (existing operation: history, transcript, target, binding all released), followed by a `conversation cleared` notice so the reset is visible in the fresh transcript.
9. **Locality**: dispatch never calls `ai_send`/`Session::send`; a recognized command adds no `AiEntry::Question`, no history entry, no turn record, and no provider request. **[Corrected in the E1 corrective round: the "no provider request" clause does not hold for `/model` — the existing selector's `GET /models` discovery fetch is a provider request. The revised network contract (corrective round, B3) supersedes this clause: no chat dispatch, no turn/history/record from the command itself; the invoked operation's own network behavior is permitted and unaltered.]** `/help`'s listing and the unknown-command notice are `AiEntry::Notice` (panel-local display, not conversation history — the same class as the existing setup/freshness notices).
10. **Rendering**: while suggestions are visible, the transcript area shows a header line (` commands · ↑↓ select · Tab complete · Enter run · Esc dismiss`), one row per suggestion (` /path — description`, highlight style identical to the dropdown's selected row), windowed around the selection bounded by the transcript height exactly as `ai_dropdown_lines_and_hits` windows. No-match shows one muted line: ` no commands match "/xyz" — Esc dismisses command mode; Enter then sends the text literally`. No mouse hits are registered for suggestion rows (keyboard-only, per the brief).
11. **MAP.md**: add `tui/src/commands.rs` to the gev-editor section in the same commit as the module.

## Checklist

- [x] Task file with source assessment + contracts recorded and committed before production code
  - Where: `tasks/2026-12-15-c3-1-command-discovery-dispatch.md`, commit `683ab1d`
  - Evidence: committed before any production file was modified (git log order)
- [x] `tui/src/commands.rs`: registry, typed ids, search/ranking, exact resolution (UI-independent, no new dependency)
  - Where: `tui/src/commands.rs` (`CommandId`, `CommandSpec`, `REGISTRY`, `search_in`/`search`, `resolve_in`/`resolve`); `pub mod commands` in `tui/src/lib.rs`
  - Evidence: module compiles with no Ratatui/editor/transport imports; no Cargo.toml change
- [x] Registry unit tests: exact/alias resolution, prefix/substring/nested discovery, stable ranking, case-insensitivity, empty query, no-match
  - Where: `tui/src/commands.rs` `#[cfg(test)]` (test-only registry with nested `/settings/ai/need` + aliases `/h`, `/backend`)
  - Evidence: `cargo test --lib commands::` exit 0, 9 passed (full output `/tmp/c31-commands-test.log` during the run)
- [x] Panel integration: derived suggestion state, Up/Down/Tab/Enter/Esc handling, dismissal + literal-send route, unknown-command notice, streaming gate
  - Where: `tui/src/app/ai_panel.rs` — `AiPanel::cmd_selected`/`cmd_dismissed`, `Model::cmd_shaped`/`cmd_suggestions`/`cmd_highlighted`, key interception in `handle_ai_key` (after the switcher/form overlays), edit-reset in `ai_insert`/`ai_delete`
  - Evidence: panel tests below; one design correction during testing — the Enter interception originally made streaming Enter inert, pre-empting the dispatch gate; it now always routes to `ai_command_enter` so the gate's notice fires (contract §8 as written)
- [x] Dispatch into existing handlers: `/help` notice, `/model` → model dropdown, `/provider` → provider dropdown, `/clear` → `clear_ai_conversation`
  - Where: `Model::ai_execute_command` / `ai_command_enter` in `tui/src/app/ai_panel.rs`; `/help` listing built from `commands::REGISTRY`
  - Evidence: `c31_local_commands_make_zero_provider_requests` (dropdown modes asserted for both selectors, help notice lists all four paths, clear empties history)
- [x] Suggestion rendering bounded/windowed by terminal space, no-match line, small-terminal safety
  - Where: `Model::ai_command_lines` + the suggestions branch in `render_ai_panel` (transcript area, same windowing as the switcher dropdown)
  - Evidence: `c31_suggestions_render_bounded_at_small_terminal_sizes` — header/rows at 80×24, window follows selection, no panic at 40×10 / 24×6 / 16×4 with an out-of-range selection, no-match line at 40×10. Note: at terminal heights where the panel has no transcript row at all (e.g. 30×6) no panel content renders — the pre-existing degenerate case the switcher dropdown shares
- [x] Panel tests: keyboard navigation/completion/dismissal, local execution of each command, zero provider requests, no history entries, normal/multiline/literal slash behavior, conversation reset + profile-binding preservation, small dimensions + selection clamping
  - Where: `tui/src/app/tests.rs`, seven `c31_*` tests (navigation/completion/dismissal; zero-requests with a recording-stub control send; unknown-command refusal + literal send after Esc; streaming gate; `/clear` releasing a named profile's binding via the real open path; ordinary/multiline/literal slash sends; small-terminal rendering)
  - Evidence: `cargo test --lib c31_` exit 0, 7 passed (after two test-side fixes: open_ai_view/DropMode paths, and draw-twice for the first-frame window height)
- [x] Full gev-editor suite with full output captured and cargo's own exit code; other suites untouched (editor only)
  - Where: full output captured to a file during the run; `git pull --ff-only` first — already up to date, baseline unchanged
  - Evidence: `cargo test --manifest-path tui/Cargo.toml` exit 0 — lib 631 passed (615 baseline + 9 registry + 7 panel), bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2, doc-tests 0; no other package modified, so no other suite was run
- [x] MAP.md updated in the module's commit
  - Where: `MAP.md` gev-editor section, `tui/src/commands.rs` entry added alongside the module
  - Evidence: same commit as the module (below)
- [x] Push `cli-daemon-g1` to submit cross-platform CI; record run reference; do not poll; stop at awaiting-evaluation
  - Evidence: push `7b481a2..35bf779` exit 0; CI run 49451038368 recorded from one `gh run list` check (queued); not polled; stopped at awaiting-evaluation

## Independent E1 evaluation (Hana, 2026-12-15)

Agent: Hana (independent evaluation; Ether implemented)
Evaluated: implementation `35bf779`, record `39f3180`, baseline `7b481a2`,
branch `cli-daemon-g1`. No production changes, no C3.2/C3.3, no gevh
integration, no merge. Evidence (probe sources, full outputs, notes) is in
Hana's evaluation folder `2026-12-15-muse-evaluation-c3-1-slash-commands/`
(registry probes 29, panel keyboard probes 37 against a counting stub that
records method+path for every request including GET, full editor suite,
CI job table). Executor tests were re-run only as a second layer.

**Verdict: not-yet.** Four reproduced blockers below. Everything else in
the brief was verified as described under "Verified" — registry ranking,
nested/alias discovery, keyboard interaction, input compatibility, local
dispatch locality (history/turn records), dropdown/proposal/streaming
interaction, `/clear` profile-binding preservation, rendering bounds,
architectural separation, scope, counts and CI all hold.

### Blockers (reproduced)

**B1. Malformed repeated leading slashes execute while the UI shows
no-match.** `resolve_in` normalizes with `trim_start_matches('/')`
(commands.rs), so `resolve("//help")`, `resolve("///model")` and
`resolve("////clear")` all resolve — and `resolve("help")` (missing slash)
resolves at API level. Panel-reachable and destructive: `//help` and
`///clear` are command-shaped, search shows the no-match state ("Enter
then sends the text literally"), but Enter's exact-resolution fallback
executes the command; `///clear` cleared a live conversation in the probe.
This violates contract 3 (whole token must equal a canonical path or
alias) and the brief's strict-execution rule. Narrow fix shape: strip
exactly one leading slash (`strip_prefix('/')`, refuse if absent) in
`resolve_in` and `names()`, plus malformed-token tests (missing/repeated
slashes) at registry and panel level. Trailing slash/punctuation,
whitespace variants, partials and segment-only tokens already refuse
correctly.

**B2. A pending Ctrl+T connection-test arm survives command keys, and its
charge disclosure is hidden behind the suggestions.** The panel rule is
that any key other than scrolling disarms the arm; command-mode Tab,
Esc-dismiss and command Enter return early before that logic. Reproduced
in all three cases: arm Ctrl+T, press Tab/Esc/Enter, press Ctrl+T again —
the charge-incurring test ran (GET + POST observed). Arming while
suggestions are visible also puts the "can incur a provider charge"
disclosure in the transcript the suggestions replace, so it is never seen
(the dropdown path re-renders its arm line; the suggestion area has no
equivalent). Down-survival matches the scrolling exemption and is not a
defect. Fix shape: disarm on command Tab/Esc/Enter (or route those keys
through the existing disarm logic), and surface the arm disclosure in the
suggestion area like the dropdown does.

**B3. `/model` on a fresh panel issues a provider request, so the
recorded "zero provider requests" claim does not hold.** With an empty
models cache, `/model` issued `GET /v1/models` (counting stub; second
open was a cache hit). This is the existing model selector's discovery
fetch — inherent to "open the existing selector" — but it contradicts the
brief's verification item and contract 9 as written, and the executor's
recording stub could not see it (its one scripted response was consumed
by the control send, so the GET hit a dead listener). `/help`,
`/provider` and `/clear` are genuinely zero-request, and no command
produced a history entry, Question entry or AI turn record. This needs
Jo's ruling: either amend the contract/claim to allow the selector's
discovery GET (no chat dispatch, no tokens, no history) or change
selector opening not to fetch. As recorded, the claim is false.

**B4. Refusal notices are invisible while suggestions replace the
transcript.** Unknown-command Enter and streaming-refusal Enter add their
local notices to the transcript, but the draw (80×24) shows only the
suggestion/no-match area — for the streaming case the user sees nothing
happen at all; the unknown case is mitigated at 80 width by the no-match
line itself, which at 40 width truncates before the literal-send half of
the route (`…Esc dism`). The notices exist and appear after Esc, but a
refusal whose feedback is not visible when issued does not meet the
brief's "clear local notice" in effect. Fix shape: render the latest
refusal/arm notice as a row in the suggestion area (as the dropdown does
for its arm line), or dismiss/keep suggestions consistently with showing
it.

### Verified (independent probes, exact observations in evidence)

- Registry: all four ranks competing in one query in exact contract
  order, stable within rank; exact-alias > prefix, alias-prefix > segment,
  segment-prefix > segment-substring, description rank-4-only; nested
  discovery (`need`, `ai/need`, `ai/n`, `settings/ai/n`), alias
  exact/prefix, case-insensitivity incl. unicode lowercase, empty query
  lists all four in registry order, determinism over 50 repeats;
  production registry exactly four commands, no aliases, no duplicates.
- Keyboard: `/` opens, filter-as-you-type, Up/Down clamp without wrap,
  Tab completes the highlighted canonical path (incl. after Down;
  no-match Tab inert), Enter executes the highlighted suggestion
  (including partials `/m`, `/` → help, `/c` → clear, per contract 6),
  Esc dismisses without executing/clearing, editing re-arms, second Esc
  closes; cursor Left/Home/End do not reset selection, Backspace/Delete/
  mid-token insert refresh; `/He` Tab → `/help`, `/HELP` executes.
- Input compatibility: ordinary and slash-mid-text messages, multiword
  `/clear now please`, leading/trailing-space `/help` all send literally;
  paste `/help` executes, paste `/clear\n` and multiline paste send
  literally, paste while dismissed re-arms; no command-state leak after
  literal send, command execution or dropdown close.
- Local dispatch: `/help` lists the registry, `/provider` opens the
  Providers dropdown, `/clear` resets — each zero requests (counting
  stub), no history/Question entries; `/help`+`/clear` produced no AI
  turn records (log kinds `[session_start]` only; a control send added
  exactly one `turn_start`). `/model` with no provider shows its notice
  visibly and opens nothing.
- Existing interactions: Ctrl+P while suggestions are up opens the
  provider dropdown and Esc returns to the suggestions; typing `/` inside
  the dropdown is its filter, no command-mode leak; streaming Esc
  dismisses suggestions only, second Esc cancels, input kept, one POST
  total; a pending proposal is preserved by `/help` and Esc-dismissal and
  dropped by `/clear`.
- Conversation reset / C1 binding: send under profile `work`, assignment
  changed to `other`, `/clear` in the still-open panel (zero requests,
  binding released), next send bound `other` and went out under its
  model/prompt — conversation-lifetime binding preserved.
- Rendering: selection row visible at 80×24 and 40×10 after Down×3, and
  alone at transcript height 1 (80×8); 24×6/16×4 render no suggestion
  rows (the documented degenerate case), no panics.
- Architecture/scope: `commands.rs` has zero imports (no Ratatui, editor
  state, transport, persistence); diff `7b481a2..35bf779` is 6 files
  (+1244/−1) — MAP, task file, ai_panel, tests, commands, one lib.rs
  line; no Cargo/dependency change, gev-ai/CLI/daemon/config/gevh
  untouched, no settings, no placeholder commands; contracts recorded
  before production code; `35bf779..39f3180` task-file-only.
- Counts reproduced exactly: full editor suite at `35bf779` exit 0 —
  lib 631 (615+9+7 by exact `#[test]` accounting), bin 7, ai_a7a 5,
  golden 2, highlight 9, state_cli 2, doc 0; 656 passed, 0 failed,
  0 ignored. Executor's 9 registry + 7 panel tests pass by name.
- CI run 49451038368 at exact head `35bf779`: completed, **11/12
  success, zero completed job failures**; the sole cancelled job is
  `installer (macos-15)` with 0 steps (never got a runner — unexecuted,
  not failed), the only unverified surface, packaging-only and untouched
  by C3.1; `test (macos-15)` and `lifecycle (macos-15)` both passed.
  No run exists at `39f3180` (`[skip ci]`, as recorded).

### Non-blocking findings and limitations

- PageUp/PageDown scroll the transcript behind the suggestions (Up/Down
  are consumed precisely to prevent this); wheel scrolling likely the
  same class, not probed.
- No-match line truncates at narrow widths (see B4); proposal preview
  wording ("Enter to review · Esc discards") is wrong while command mode
  owns those keys; `/c`+Enter clearing and `/`+Enter help are contracted
  highlighted-execution, flagged for Jo's awareness, not defects.
- Registry has no duplicate/shadowing validation (deterministic
  first-wins; worth a guard before C3.2 grows the table); case handling
  is `to_lowercase`, not full case folding (ASCII commands, optional);
  multi-word description search is API-only (panel excludes whitespace).
- Suggestions render branch does not clear `dropdown_hits` (stale hits
  are inert — mouse handler only reads them with the dropdown open).
- Binary-size delta (+11,960) verified arithmetically only, not rebuilt.
  Stored-auth `/model` discovery GET not probed (keyless stub; the fetch
  path differs but a request is issued by construction). Real-terminal
  rendering not tested (TestBackend, as with the executor tests).

Status: awaiting Jo's acceptance of this verdict and a corrective round
for B1/B2/B4 plus Jo's ruling on B3. No production changes, no C3.2/C3.3,
no gevh integration, no merge into main.

## Corrective round — E1 (Ether, 2026-12-15)

Agent: Ether (corrective round); Hana (E1 evaluation above)
Started: 2026-12-15T12:37:23+08:00
Baseline: `c6a37ea` (Hana's E1 not-yet verdict). Jojo accepted the
not-yet verdict and directed this targeted corrective round.

### Follow-up prompt (verbatim, Jojo)

C3.1 E1 not-yet verdict accepted. Perform the targeted corrective round against `c6a37ea`.

### B1 — Strict resolution
Require exactly one leading slash and a whole canonical or registered alias match, case-insensitively. Missing or repeated leading slashes must not resolve. Search and execution must agree on malformed tokens.

### B2 — Confirmation lifecycle
Preserve the existing Ctrl+T charge-confirmation disarming contract across all command keyboard paths, including early returns.

Prefer handling confirmation lifecycle before command-specific interception rather than duplicating disarming across individual branches.

Ensure the charge disclosure is visible while command suggestions are active.

### B3 — Revised network contract
The existing GET /models discovery request is allowed. Do not alter the existing selector's discovery behavior.

Local commands must not themselves initiate chat completions, create AI turns, enter conversation history or produce AI turn records. Network operations belonging to the invoked existing functionality remain permitted.

Update the contract and test assertions accordingly. Count requests by method and endpoint, distinguishing model discovery from chat dispatch.

### B4 — Visible feedback
Unknown-command and streaming-refusal notices must be visible immediately while command mode is active.

Ensure essential instructions remain readable at narrow terminal widths. Reuse existing notice state where practical.

### Additional interaction ruling
For destructive commands such as /clear, an automatically highlighted partial match alone is insufficient for execution.

Require an exact command, explicit suggestion selection through navigation, or canonical completion with Tab before execution. Do not add a confirmation dialog for an exact /clear.

### Verification
Reproduce the reported defects before correcting them and retain regression tests.

Preserve existing input behavior, C1 conversation binding, selector behavior, keyboard shortcuts and streaming cancellation.

Run targeted verification and the complete editor suite. Capture full output and actual exit codes. Submit CI and stop for Hana's E2.

No settings interface, command-set expansion, keyboard rebinding, new crate, gevh integration or unrelated refactoring.

### Revised contracts (this round)

- **B1 (supersedes contract 3's implementation, not its intent):**
  `resolve_in` strips exactly one leading slash via
  `strip_prefix('/')` and refuses when it is absent or when a
  second slash follows; `names()` likewise strips exactly one
  slash from each registered name. Search and execution agree:
  a token search shows as no-match (`//clear`, `///clear`)
  also refuses on Enter.
- **B2:** the panel-level Ctrl+T arm lifecycle is handled in
  `handle_ai_key` BEFORE command-specific interception: any key
  other than Ctrl+T itself and the scrolling keys
  (Up/Down/PageUp/PageDown — the existing exemption) clears
  `test_arm`, so command Tab, Esc-dismiss and command Enter
  disarm exactly like ordinary keys. The suggestion area renders
  the armed test's charge disclosure as its own row, mirroring
  the switcher dropdown's arm line.
- **B3 (REVISED network contract — this plainly supersedes
  contract 9's "no provider request" phrasing and the original
  checklist's "zero provider requests" wording, which Hana's E1
  showed does not hold):** a local command never itself
  initiates a chat completion (no `POST …/chat/completions`),
  creates no AI turn, enters no conversation history and
  produces no AI turn record. Network operations belonging to
  the invoked existing functionality remain permitted — in
  particular the model selector's existing `GET /models`
  discovery fetch when `/model` opens it on a cold cache. That
  behavior is NOT altered. Tests count requests by method and
  endpoint, distinguishing `GET /v1/models` (discovery) from
  `POST /v1/chat/completions` (chat dispatch).
- **B4:** refusal feedback is mirrored into a panel field
  (`cmd_notice`) alongside the existing transcript notice
  (`ai_notice` — the existing notice state, unchanged); the
  suggestion area renders it as a visible row while command
  mode is active, wrapped at the panel width. The no-match
  state renders as short separate lines (match line, Esc line,
  literal-send line) so the essential instructions stay
  readable at narrow widths instead of truncating mid-route.
- **Destructive-command ruling:** destructiveness is a
  registry property — `CommandSpec.destructive` (`/clear` is
  the only destructive production command; the mechanism is
  generic for C3.2). Enter on a command-shaped input executes
  in this order: (a) an exact whole-token resolution always
  executes (no confirmation dialog for an exact `/clear`);
  (b) otherwise the highlighted suggestion executes only if it
  is non-destructive, OR the user explicitly navigated
  (Up/Down) or completed with Tab during this input; an
  automatically highlighted destructive partial match refuses
  with a local notice naming the three routes. This amends
  contract 6/7 for destructive commands only; non-destructive
  highlighted execution (e.g. `/m` → `/model`, `/` → `/help`)
  is unchanged.

### Reproduction (before any fix)

Regression tests were written first and run against the
uncorrected code at `c6a37ea`
(`cargo test --manifest-path tui/Cargo.toml --lib -- malformed_tokens_do_not_resolve c31_e1_`,
full output `/tmp/c31e1-repro.log`, cargo exit 101):
**1 passed, 5 failed**, each failure the reported defect —

- `commands::tests::malformed_tokens_do_not_resolve` (B1):
  `resolve("help")` returned `Some(Help)` — missing/repeated
  slashes resolve at API level.
- `c31_e1_repeated_slashes_do_not_execute` (B1): `///clear`
  was consumed by Enter (input cleared) against a live
  conversation while the suggestions showed no-match.
- `c31_e1_command_keys_disarm_the_ctrl_t_arm` (B2): the
  armed Ctrl+T charge disclosure did not render while the
  suggestions were active (first failing assertion; Hana's
  E1 probe separately reproduced the arm surviving
  Tab/Esc/Enter and the test then running).
- `c31_e1_refusal_notices_are_visible_while_command_mode_is_active`
  (B4): the drawn panel contained no "unknown command" text
  while command mode was active.
- `c31_e1_clear_needs_exact_navigation_or_completion_not_auto_highlight`
  (destructive ruling): Enter on auto-highlighted `/c`
  executed the clear (input consumed).
- `c31_e1_model_discovery_is_allowed_but_no_command_dispatches_chat`
  (B3) **passed** on the uncorrected code, as expected: it
  pins Jojo's revised contract, and the behavior already
  satisfies it — exactly one `GET /v1/models` from `/model`,
  zero chat dispatches. The B3 defect was in the recorded
  claim and the old test's assertion, not in the selector's
  behavior; Hana's counting-stub observation (the GET
  exists) is the reproduction of the claim's falsity, and
  the contract text + the pre-existing test are corrected
  in this round.

### Corrective-round checklist

- [x] Reproduce the E1 blockers before correcting them; retain the regression tests
  - Where: `tui/src/commands.rs` (`malformed_tokens_do_not_resolve`), `tui/src/app/tests.rs` (five `c31_e1_*` tests + the `ai_stub_counting` method+endpoint stub), commit `3d0ac33`
  - Evidence: pre-fix run exit 101, 5 failed / 1 passed, failures itemized in the Reproduction section above; the tests stay in the suite permanently
- [x] B1 — strict resolution: exactly one leading slash, whole canonical/alias match, case-insensitive; search and execution agree on malformed tokens
  - Where: `tui/src/commands.rs` — `resolve_in` (`strip_prefix('/')`, second slash refuses), `names()` (single-slash strip)
  - Evidence: `malformed_tokens_do_not_resolve` + `c31_e1_repeated_slashes_do_not_execute` pass; `///clear` against a live conversation now refuses with the unknown-command notice and preserves history and input
- [x] B2 — Ctrl+T arm lifecycle before command interception; charge disclosure visible while suggestions are active
  - Where: `tui/src/app/ai_panel.rs` — `handle_ai_key` disarms `test_arm` before the command block (any key except Ctrl+T itself and the scrolling keys, the existing exemption); `ai_command_lines` pins the arm disclosure row, mirroring the dropdown's arm line
  - Evidence: `c31_e1_command_keys_disarm_the_ctrl_t_arm` — disclosure drawn with suggestions up; Tab, Esc-dismiss and command Enter each disarm (a following Ctrl+T only re-arms; the counting stub records zero requests across all three scenarios)
- [x] B3 — revised network contract recorded and asserted; selector discovery behavior unaltered
  - Where: this file (revised contract above + the correction note on contract 9); `tui/src/app/tests.rs` — `ai_stub_counting` counts by method+endpoint; pre-existing test renamed `c31_local_commands_make_no_chat_dispatches` with its assertions reworded to the revised contract
  - Evidence: `c31_e1_model_discovery_is_allowed_but_no_command_dispatches_chat` — `/help`+`/provider`+`/clear` record zero requests of any kind; `/model` on a cold cache records exactly `["GET /v1/models"]`, no `POST /v1/chat/completions`, no history/Question entries; second open is a cache hit with no further request
- [x] B4 — refusal notices visible immediately while command mode is active; essential instructions readable at narrow widths
  - Where: `tui/src/app/ai_panel.rs` — `cmd_notice` mirror set by the unknown-command, streaming-refusal and destructive-refusal paths; `ai_command_lines` pins feedback rows (arm, then notice) above the suggestion body, wraps every line at the panel width, and renders the no-match state as short separate lines
  - Evidence: `c31_e1_refusal_notices_are_visible_while_command_mode_is_active` — unknown-command and streaming refusals drawn at 80×24 in the same frame; the literal-send route renders whole at 40 wide. One design note: during testing the pinned rows initially scrolled away under the suggestion windowing (transcript height 2 in the test draws) — pinning, not just prepending, is what makes the feedback survive; the mirrored notice texts are worded compactly so their essential route fits the area's few rows at narrow widths, while the transcript notices keep the full wording
- [x] Destructive-command ruling: `/clear` requires an exact token, explicit navigation, or Tab completion; no confirmation dialog for an exact `/clear`
  - Where: `tui/src/commands.rs` — `CommandSpec.destructive` (generic registry property; `/clear` is the only destructive production command); `tui/src/app/ai_panel.rs` — `cmd_navigated`/`cmd_completed` panel state (set by Up/Down and Tab, reset by any edit), `ai_command_enter` resolves exact first, then applies the guard to highlighted destructive partials
  - Evidence: `c31_e1_clear_needs_exact_navigation_or_completion_not_auto_highlight` — auto-highlighted `/c` refuses (input and conversation kept, destructive notice); Tab-completed `/clear` and navigated `/cl` execute; exact `/clear` execution is covered by the pre-existing tests, unchanged
- [x] Preservation: existing input behavior, C1 conversation binding, selector behavior, keyboard shortcuts, streaming cancellation
  - Evidence: the full editor suite (below) passes with all pre-existing tests unmodified in behavior — the only pre-existing test touched is the B3 rename/rewording above, whose assertions (chat-body counts, history, dropdown modes) are unchanged in substance; `c31_clear_releases_the_conversation_profile_binding`, the dropdown/keyboard and streaming tests all pass
- [x] Full gev-editor suite with full output captured and cargo's own exit code, after `git pull --ff-only` (already up to date)
  - Evidence: `cargo test --manifest-path tui/Cargo.toml` at `4e639fb`, full output `/tmp/c31e1-full.log`, **exit 0** — lib 637 passed (631 + 6 new: 1 registry + 5 panel), bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2, doc-tests 0; targeted run (`-- c31_ malformed_tokens`) exit 0, 13 passed. Editor only was touched, so no other suite was run
- [x] Push `cli-daemon-g1` to submit cross-platform CI; record the run; do not poll; stop at awaiting-evaluation for Hana's E2
  - Evidence: push `c6a37ea..4e639fb` exit 0; CI run 49465322807 (workflow `test`, head `4e639fb`) recorded from one `gh run list` check as queued; not polled; not merged to main

Decisions made without guidance (corrective round):
- Destructiveness is a generic `CommandSpec.destructive` registry flag rather than a Clear special case in the panel (the brief allowed either; recorded here and in the revised contracts).
- The suggestion-area refusal mirror (`cmd_notice`) is worded compactly, separately from the full transcript notice, so the essential route fits the suggestion area's few rows at narrow widths; the transcript wording is unchanged.
- One test-side correction during the round: the B2 test's Enter scenario initially ran the connection test with its own first Ctrl+T because the previous scenario's re-arm was still live — a cursor-key disarm was added between scenarios; the production behavior under test was not involved.

## Independent E2 evaluation (Hana, 2026-12-15)

Agent: Hana (independent targeted E2 evaluation; Ether implemented)
Evaluated: implementation `4e639fb`, record `c861050`, E1 baseline
`c6a37ea`, branch `cli-daemon-g1`. Scope: re-run the four E1 blocker
reproductions plus the destructive-command ruling, exact-vs-highlighted
precedence, and CI run 49465322807; E1 evidence reused where unchanged.
No production changes, no C3.2/C3.3, no gevh integration, no merge.
Evidence in Hana's folder
`2026-12-15-muse-evaluation-c3-1-e2-slash-commands/` (37 independent
probe tests across three legs — real key paths, counting stubs
recording method+path including GET, TestBackend draws with
`term_size` set as the real app does on resize; executor tests re-run
only as a second layer).

**Verdict: not-yet.** B1, B3 (as revised), the destructive ruling, and
B2's disarming lifecycle are closed, and B2/B4 feedback is readable at
ordinary sizes. One reproduced blocker remains: at constrained
terminal sizes the pinned feedback's essential wording is still cut
while a second Ctrl+T can dispatch.

### Blocker (reproduced) — constrained-size charge disclosure and refusal routes are cut

`ai_command_lines` caps pinned feedback at the transcript row count
(`pinned_shown = pinned.len().min(last_visible)`) and the essential
clause sits at the end of each wrapped line. At sizes where the panel
renders and suggestions are active (not the documented transcript=0
degenerate case), the charge wording / essential route falls off:

- Disclosure (arm while suggestions visible, provider name `stub` —
  the short case): full at 80×24, 40×24, 30×24, 24×24; charge wording
  absent at 40×10 (drawn text ends "…sends one minimal chat request,
  which"), 30×15, 24×20, 20×24 and 16×24 (even at transcript=6),
  80×8. A second Ctrl+T still dispatched `GET /v1/models` +
  `POST /v1/chat/completions` at 80×8, 40×10, 20×23, 16×23 and 16×10
  with the charge disclosure never on screen. This does not meet B2's
  "ensure the charge disclosure is visible while command suggestions
  are active" at those sizes.
- Refusals: all readable at 80×24/40×24, unknown/streaming already at
  40×10; but the no-match literal-send line (body row 3) is cut at
  transcript ≤2 including 80×10 and 40×10, the destructive refusal at
  40×10 shows no complete route ("…auto-highlight is not enough ·
  type"), unknown/streaming lose route parts at 30×10 and 24×15, and
  arm+refusal together pushes the refusal out entirely at 80×10 and
  truncates both at 40×10.
- Fix shape: front-load/shorten the pinned wording so the charge
  clause and the essential route land in the first rows (the
  transcript wording need not change), and/or give pinned feedback
  more rows. Regression draws should set `term_size`: the stock
  `draw_text` leaves it `(0,0)`, pinning transcript=2 at every height,
  so the corrective round's "80×24" visibility evidence was really
  transcript=2 draws.
- Distinguished, not counted in this blocker: heights ≤7
  (transcript=0) render no disclosure/refusal at all yet Ctrl+T×2
  still dispatches — the documented pre-existing degenerate case,
  recorded here for its dispatch consequence.

### Verified closed

- **B1 strict resolution**: 42 malformed/partial tokens resolve
  `None` (missing slash, repeated slashes, trailing junk, whitespace,
  backslash/fullwidth lookalikes, partials); panel discovery shows
  no-match for the same tokens, so search and execution agree.
  E1 reproductions re-run: `//help`+Enter refuses (input kept,
  unknown notice, 0 requests; Esc+Enter then sends literally);
  live-conversation `///clear`/`//clear`/`////clear`/`//CLEAR` typed
  and `///clear` pasted all refuse with history intact. Exact
  case-insensitive commands still execute; alias/nested strictness
  holds against the test registry (`//h`, `//settings/ai/need`,
  segment-only tokens refuse).
- **B2 disarming**: all 22 command keyboard paths disarm a pending
  arm (Tab complete/no-match, Esc-dismiss, Enter on
  help/clear/provider/model/unknown/destructive-refusal/
  streaming-refusal, typing, Backspace/Delete, Left/Right/Home/End,
  Ctrl+P, Ctrl+C, BackTab, F1, Space, arm-then-type-`/`); the second
  Ctrl+T only re-arms, zero dispatched requests. Scrolling exemption
  (Up/Down/PageUp/PageDown) intact as contracted. Paste does not
  disarm — pre-existing (paste is not a key, same outside command
  mode), non-blocking.
- **B3 revised network contract**: the only request any local command
  causes is the model selector's cold-cache `GET /v1/models` (warm
  opens are cache hits, incl. `/MODEL` and `/m`+Enter); `/help`,
  `/provider`, `/clear`, unknown-command, destructive and streaming
  refusals record zero requests of any kind, no history entries, no
  Question entries, and no AI turn records (log kinds exactly
  `["session_start"]` across all commands+refusals; a control send
  adds exactly one `turn_start` + chat POST). Streaming `/model`
  refuses with no discovery GET.
- **Destructive ruling**: 15 auto-highlighted-`/clear` partials
  refuse (prefix, description-only `/reset`/`/conversation`/…,
  substring), input and conversation kept, second Enter refuses
  again; exact `/clear`/`/CLEAR`/pasted executes on one Enter, no
  dialog; explicit navigation (including clamp-at-end keypress,
  away-and-back) and Tab completion authorize; editing invalidates
  prior authorization in all 10 probed variants (type, Backspace,
  Delete, paste, mid-token insert, delete+retype to the same partial,
  Tab-then-Backspace, navigate-then-type, Esc-dismiss+edit-rearm);
  cursor-only movement, PageUp/PageDown and a Ctrl+P dropdown
  round-trip preserve authorization (not edits); the streaming gate
  applies to an authorized clear and the cancel path is fail-closed.
- **Exact vs deliberately highlighted**: divergence is unreachable
  with the production registry — every exact token's suggestion set
  is a singleton (`search("help")=[/help]`, likewise model/provider/
  clear, both cases; no aliases, no cross-substring), edits/Tab reset
  the selection and navigation clamps to the only row, so Enter
  always executes the visibly intended command on every probed path.
- **CI/counts/scope**: run 49465322807 completed **12/12 success** at
  exact `4e639fb` (test/lifecycle/installer ×
  ubuntu/windows/macos-15/macos-15-intel, including the
  `installer (macos-15)` job cancelled unexecuted in E1); no run at
  `c861050` (`[skip ci]`). Full editor suite reproduced exit 0 — lib
  637 (631+6 as claimed), bin 7, ai_a7a 5, golden 2, highlight 9,
  state_cli 2, doc 0. Diff `c6a37ea..4e639fb` is 4 files (task file,
  `ai_panel.rs`, `tests.rs`, `commands.rs`); `4e639fb..c861050` is
  task-file-only; no Cargo/dependency, gev-ai/CLI/daemon/config/gevh
  changes, no C3.2/C3.3 surface, not merged into main.

### Non-blocking findings

- The switcher dropdown's Ctrl+T arm line is a single unwrapped row:
  charge wording cut even at 80×24 (whole only at 120×24).
  Pre-existing and outside B2's suggestion-area contract, but the
  same charge-visibility defect class — recommend covering it in the
  same front-load/wrap fix.
- Exact-first Enter is a latent trap for registry growth: once C3.2
  adds prefix-sharing nested paths or aliases, deliberate
  highlighting of a non-exact row would be overridden by the exact
  command. Unreachable today and exact-first is the recorded order;
  recommend highlighted-first-when-navigated at that point, with a
  guard test.
- Nested-path repeated-slash discovery (`//ai/need` substring-matches
  a future `/settings/ai/need` in search while `resolve` refuses) and
  malformed-spec normalization (`names()` `unwrap_or`) — C3.2 guard
  class, unreachable in the production registry at `4e639fb`.
- Limitations: keyless stub only (stored-auth discovery GET not
  probed; permitted either way under the revised contract);
  TestBackend rendering, not a real terminal.

Status: awaiting Jo's acceptance of this verdict and a narrow
corrective round for the constrained-size feedback blocker. No
production changes, no C3.2/C3.3, no gevh integration, no merge into
main.

## E2 corrective round (Ether, 2026-12-15)

Agent: Ether (E2 corrective round)
Started: 2026-12-15T14:02:03+08:00
Baseline: `c6704d1` (Hana's E2 evaluation, verdict not-yet). Scope is
ONLY the remaining constrained-size feedback blocker. B1, B2's
disarming lifecycle, B3's revised network contract and the
destructive-command ruling are verified closed by E2 and are not
reopened. The exact-first and nested-path non-blocking findings in
E2 are **deferred to C3.2 by Jojo's ruling** (when the registry
actually grows) — not acted on in this round.

### User prompt (verbatim, E2 corrective round)

E2 not-yet verdict accepted. Address only the remaining constrained-size feedback blocker in the evaluation at `c6704d1`.

1. Shorten and front-load essential feedback. Charge disclosure and required user actions must appear before supplementary explanation.
2. If available rendering space cannot display the essential charge disclosure, do not permit the second Ctrl+T to dispatch. Handle terminal resizing between confirmation presses.
3. Apply the same charge-disclosure guarantee to the existing provider/model dropdown.
4. Keep unknown-command, streaming and destructive-command refusal instructions compact and readable.
5. Verify actual rendered output with term_size explicitly initialized, covering Hana's failing terminal dimensions. Assert both visible disclosure and counted network requests.
6. Retain regression tests and run the complete editor suite.

Do not redesign the panel, introduce another notification system or expand the command registry.

Defer the exact-first and nested-path concerns to C3.2, when the registry actually grows.

Submit CI and stop for narrow E3 verification of this blocker only.

### Revised contracts (E2 round)

- **Front-loaded pinned wording.** The suggestion-area and dropdown
  arm line for a connection test reads, in order: the required
  action (`press Ctrl+T again to test {name}`), the essential charge
  clause (`can incur a provider charge`), then the supplementary
  explanation (`it sends one minimal chat request`). Wrapping may
  cut the supplementary tail; it must not be able to cut the action
  or the charge clause at any size where dispatch is permitted (see
  the gate). The transcript arm notice keeps its existing wording.
- **Dispatch gate.** The second Ctrl+T dispatches only if the
  essential charge disclosure (action + charge clause) fits the
  rendering space in effect at that press: the wrapped essential
  rows must fit the pinned rows available in the active rendering
  context (command suggestions: pinned first in the transcript
  rows; provider/model dropdown: pinned under its header row;
  plain transcript: the whole arm notice must fit the transcript
  window). Space is derived from `term_size` — which the resize
  handler updates before the next key is handled — through the same
  panel-height functions the draw uses, so a resize between the two
  presses is judged at the second press's size, in both directions.
  When the size is wholly unknown (`term_size` never initialized —
  impossible in the real app, which seeds it from the terminal at
  startup) the legacy path is kept. A blocked press does NOT
  dispatch, does NOT consume the arm (enlarge and press Ctrl+T
  again), and says so locally (transcript notice + `cmd_notice`
  mirror in command mode).
- **Dropdown parity.** The switcher dropdown's arm lines (test and
  removal) are wrapped at the panel width and pinned with the
  header above the windowed list rows, so the same front-loaded
  wording and the same gate apply there.
- **Compact refusals.** The suggestion-area refusal mirrors put the
  required action first: unknown command names the literal-send
  route first; streaming refusal leads with `Esc cancels the
  stream`; destructive refusal already leads with the command and
  its routes and is unchanged in substance. The no-match body lists
  the literal-send line before the Esc line. Transcript wordings
  are unchanged.

### Checklist (E2 round)

- [x] Reproduce the blocker at `c6704d1` with rendered-output tests
  at Hana's failing dimensions (`term_size` explicitly set)
  - Evidence: six new `c31_e2_` tests in `tui/src/app/tests.rs` run
    at `c6704d1` — exit 101, **0 passed / 6 failed**, each failure
    the reported defect: charge disclosure cut at 40×10 (drawn text
    ends before the charge clause); dropdown arm line cut at 80×24;
    no-match literal-send route cut at 80×10; second Ctrl+T
    dispatched `GET /v1/models` + `POST /v1/chat/completions` with
    the disclosure unshown at 16×10, after a shrink between presses
    (80×24 → 16×10), and in the plain panel at 20×10. Full output
    `/tmp/c31e2-repro.log`
- [x] Front-loaded, shortened pinned arm wording (command area +
  dropdown), transcript wording unchanged
  - Where: `tui/src/app/ai_panel.rs` — `test_arm_essential` /
    `test_arm_pinned` (action, then charge clause, then the
    supplementary explanation); used by `ai_command_lines` and the
    dropdown arm line. The transcript arm notice keeps its A6g
    wording
- [x] Second-Ctrl+T dispatch gate, evaluated at the second press's
  current size (resize between presses, both directions), in
  command mode, the provider/model dropdown, and the plain panel
  - Where: `ai_test_connection` (the single funnel both Ctrl+T key
    paths reach) refuses to dispatch when
    `test_disclosure_fits` fails; the arm is KEPT and a local
    notice says why (`does not fit this terminal size — enlarge
    the terminal, then press Ctrl+T again`), mirrored into
    `cmd_notice` in command mode. `test_disclosure_fits` measures
    the essential text's wrapped rows against the active context's
    pinned rows (suggestions: pinned first; dropdown: header +
    pinned; plain transcript: the whole arm notice against the
    follow window), with space from `ai_disclosure_area` —
    derived from the current `term_size` through the draw's own
    panel-height functions, so a resize between presses (the
    resize handler updates `term_size` before the next key) is
    judged at the second press's size in both directions. Wholly
    unknown size (never initialized, no draw) keeps the legacy
    path — impossible in the real app
  - Evidence: `c31_e2_second_ctrl_t_cannot_dispatch_when_the_disclosure_cannot_fit`
    (16×10, 20×10, 24×15 blocked with zero requests; the 16×24
    invariant — dispatch exactly when the disclosure was fully
    drawn), `c31_e2_resize_between_presses_is_judged_at_the_second_press`
    (arm 80×24 → shrink 16×10 → blocked → regrow → dispatch; and
    arm small → grow → dispatch),
    `c31_e2_plain_panel_arm_is_gated_by_the_same_disclosure_rule`
- [x] Dropdown arm lines wrapped and pinned with the header
  - Where: `ai_dropdown_lines_and_hits` — arm lines (test and
    removal) wrapped at `ai_panel_width` when a width is known
    (whole single line before any draw, as before), header + arm
    rows pinned above the windowed list rows; hit offsets are
    computed over the final assembled rows as before
  - Evidence: `c31_e2_dropdown_arm_line_is_wrapped_and_gated_the_same_way`
    (whole charge clause drawn at 80×24; 40×10 blocked, zero
    requests); the pre-existing `a6gc_delete_arm_shows_in_the_dropdown…`
    and dropdown suites pass unmodified
- [x] Compact, front-loaded refusal mirrors; no-match body order
  - Where: `ai_panel.rs` — unknown mirror `Enter sends literally ·
    unknown command · Esc dismisses`; streaming mirror `Esc
    cancels the stream · commands unavailable while a request is
    streaming`; destructive mirror `{path} is destructive · type
    fully, ↑↓-select or Tab-complete, then Enter`; no-match body
    lists the literal-send line before the Esc line; when an arm
    and a refusal compete for the pinned rows, the arm's
    supplementary tail yields before the refusal does.
    Transcript wordings unchanged
  - Evidence: `c31_e2_refusal_routes_stay_readable_at_constrained_sizes`
    (no-match route at 80×10/40×10, unknown route at 30×10,
    destructive routes at 40×10, streaming route at 30×10, arm +
    refusal both drawn at 80×10)
- [x] Regression tests: rendered disclosure + counted requests at
  40×10, 80×10, 20×24, 16×24 (and the other E2 dims), blocked =
  zero requests, permitted = exactly the test's GET+POST
  - Evidence: the six `c31_e2_` tests draw with `term_size`
    explicitly set to the draw size and assert the actual rendered
    text (whitespace-squashed across wrapped rows) plus the
    counting stub's method+endpoint record: permitted sizes
    (80×24, 80×10, 40×10, 40×24, 20×24) record exactly
    `["GET /v1/models", "POST /v1/chat/completions"]`; blocked
    sizes record zero. Targeted run (`-- c31_`): exit 0, 18 passed
- [x] Complete gev-editor suite, full output captured, cargo's own
  exit code, after `git pull --ff-only`
  - Evidence: `cargo test --manifest-path tui/Cargo.toml` at the
    fix revision, full output `/tmp/c31e2-full.log`, **exit 0** —
    lib 643 passed (637 + 6 new), bin 7, ai_a7a 5, golden 2,
    highlight 9, state_cli 2, doc-tests 0. Editor only was touched
- [x] Push `cli-daemon-g1` to submit CI; record the run; do not
  poll; stop at awaiting-evaluation for Hana's narrow E3
  - Evidence: push `c6704d1..a2511de` exit 0; CI run 49476690953
    (workflow `test`, head `a2511de`) recorded from one
    `gh run list` check as queued; not polled; not merged to main

E2 corrective round completed: 2026-12-15T14:09:00+08:00.
Status: awaiting-evaluation — Hana's narrow E3 verification of the
constrained-size feedback blocker only. Commits: reproduction
`67f649e`, fix `a2511de` (CI-tested head), this close-out record.

## Independent E3 evaluation (Hana, 2026-12-15)

Agent: Hana (independent narrow E3 evaluation; Ether implemented)
Evaluated: implementation `a2511de`, record `154de76`, E2 baseline
`c6704d1`, branch `cli-daemon-g1`. Scope: only the remaining E2
constrained-size feedback blocker — previously failing dimensions
with rendered output and counted requests, disclosure/dispatch
gating in suggestions, dropdowns and the plain panel, shrink/grow
between presses, retained arms, transcript scrolling,
displayed-vs-fits, compact refusal wording accuracy, and CI run
49476690953. E1/E2 evidence reused for all closed contracts; the
full command-discovery evaluation was not repeated. No production
changes, no C3.2, no merge. Evidence in Hana's folder
`2026-12-15-muse-evaluation-c3-1-e3-slash-commands/` (25 independent
probe tests across three legs — real key paths, counting stubs,
drawn TestBackend output including frames at the real app's
inline-viewport height; executor tests re-run only as a second
layer).

**Verdict: not-yet.** The front-loaded wording and gate work at
ordinary sizes and in the executor's full-frame geometry, and
resize/scroll/retained-arm behavior holds — but the gate's fit-math
does not match the real draw geometry, so blind dispatch remains
reproducible, and the compact refusal mirrors misdescribe the two
key sequences Jo's E3 brief named.

### Blockers (reproduced)

**1. Gate geometry ≠ real draw geometry (heights 8–11, plus a width
off-by-one).** `ai_disclosure_area` derives transcript rows from the
full terminal height (`th − framed − footer − search` through
`visible_panel_rows`), but the real app draws into an inline
viewport of `desired_height()` rows capped at ~80% of `th`
(`terminal.rs` `adapt_height`, `app.rs` cap). At terminal heights
8–11 (default theme) the gate overcounts: th=8 gate 1 vs drawn 0
transcript rows, th=9 2 vs 0, th=10/11 2 vs 1; equal from th=12.
Drawn at real viewport height (`term_size=(w,h)`, frame height
`desired_height()`), armed via real Ctrl+T, the second press
dispatched `GET /v1/models` + `POST /v1/chat/completions` with the
charge clause cut or absent in all three contexts: suggestions
40×10/40×11 (only `press Ctrl+T again to test stub —` drawn),
80×9/40×9/80×8 (no transcript row at all); dropdown 80×10/80×11
(header row only, arm line below the fold), 80×9; plain 80×10/80×11
(notice tail only), 60×10, 64×10 with long transcript/scrollbar,
80×9. The executor's `c31_e2_draw` draws at frame height = terminal
height, which the real app never does at these sizes, so its
40×10/80×10 "visible + dispatch" evidence overstates the transcript
by one row and its six tests pass while missing these cells.
Separately, a width off-by-one: the gate wraps the essential text
at `tw − framed` (18 at 20-wide) while the render wraps at 17
(scrollbar column), so at **20×18** and **arm+refusal 20×24** the
drawn pinned rows end `…can incur / a provider` (charge word cut)
yet the second Ctrl+T dispatched — even in full-frame geometry.
Fix shape: derive the gate's space from the same allocation the
draw uses (`desired_height()`/cap content rows and the render wrap
width), or gate on last-drawn visibility; regression draws must use
real viewport height.

**2. Compact refusal wording misdescribes the actual key
sequences.** Verified by pressing the keys: the unknown-command
mirror `Enter sends literally · unknown command · Esc dismisses`
states Enter as sufficient — Enter alone does not send (input kept,
zero requests, refusal repeats); literal sending requires **Esc
then Enter** (verified: exactly 1 POST). At 40×10 the mirror is the
only instruction drawn, so a user following it literally presses
Enter and nothing sends. The streaming mirror `Esc cancels the
stream · …` likewise omits that while suggestions are active the
first Esc only dismisses them (still streaming) and a **second Esc**
cancels. The destructive mirror is accurate and all three routes
(type fully / ↑↓-select / Tab-complete, then Enter) were verified.
Fix is wording-only and front-loadable, e.g. `Esc, then Enter sends
literally` and `Esc Esc cancels the stream`.

**3. Remove-arm second Del is ungated.** The dropdown removal arm
line is wrapped/pinned by this round, but `ai_remove_provider` has
no fit/display gate and the undo clause ends the line. With a
managed provider (real `ai.toml`), the second Del removed the
provider (2→1, file rewritten) with `cannot be undone` not drawn at
40×10, 16×10, 80×8 (full frame) and 80×10, 40×10 (real geometry);
visible at 80×24. Same confirmation-without-displayed-disclosure
class as the test arm; the E2 dropdown-parity contract gated the
test arm explicitly, so this is recorded as a blocker in that class
for Jo to scope.

### Secondary feedback gaps (no dispatch)

- The blocked-press mirror (`test blocked…enlarge terminal`) is
  never drawn at the blocked sizes 16×10/20×10/24×15 — the arm's
  essential rows fill the pinned area and the mirror is appended
  past the cap; the transcript notice is behind the suggestions.
- Arm + refusal at 40×10: charge clause drawn and dispatch
  permitted, but the refusal's literal-send route is absent
  (executor tested this pair only at 80×10).
- Residual refusal truncations at 30×10/24×15: no-match route cut
  after `Enter then sends the text`, destructive cut after
  `↑↓-select or`, unknown cut after `· Esc`.
- Plain-panel whole-notice over-block (30×15/24×20/20×24 charge +
  action drawn but blocked) is fail-closed and by contract; noted
  only.

### Verified

- Full-frame geometry / heights ≥12: dispatch exactly when the
  essential disclosure is fully drawn — suggestions matrix 41/42
  cells (the 20×18 failure above), dropdown and plain matrices with
  no blind dispatch; E2's 20×24/16×24 cells now draw and dispatch
  correctly; blocked cells dispatch zero with the arm retained
  (grow + redraw + press then dispatches); long provider names
  (30/45/58 chars) fail-closed, no blind dispatch; long input,
  search-bar-open and form contexts cannot reach the gate armed.
- Resize between presses, all contexts, with redraw as the real app
  does: arm large → shrink → blocked (zero requests, arm retained)
  → grow → dispatch; arm small → grow → dispatch; shrink to
  degenerate → blocked; shrink-still-fits → dispatch.
- Scrolling: arming while scrolled up snaps follow and shows the
  disclosure before dispatch; scrolling away after display and then
  confirming is the contracted exemption (disclosure was
  displayed); a blocked arm plus scrolling stays blocked.
- Retained arms / context switches: paste plain↔suggestions, Tab
  Providers↔Models (Ctrl+T in Models only notices, zero dispatch),
  dropdown navigation over 13 providers keeps the disclosure
  pinned, blocked arm then typing/Esc/scroll/paste/Ctrl+P all zero
  dispatch, dropdown Esc disarms. No-draw resize and unknown-size
  legacy dispatch are harness-only: the real event loop draws
  between events and seeds `term_size` at startup.
- CI run 49476690953 completed **12/12 success** at exact
  `a2511de` (test/lifecycle/installer ×
  ubuntu/windows/macos-15/macos-15-intel); no run at `154de76`
  (`[skip ci]`). Editor suite reproduced exit 0 — lib 643 (637+6),
  bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2, doc 0;
  executor `c31_e2_*` 6/6 by name (geometry caveat above). Scope
  `c6704d1..a2511de` is 3 files (task file, `ai_panel.rs`,
  `tests.rs`); `a2511de..154de76` task-file-only; no
  Cargo/commands.rs/ai/cli/daemon/config/gevh changes, no C3.2
  surface, not merged into main.

Status: awaiting Jo's acceptance and a narrow corrective round —
gate space derived from the real draw allocation (and render wrap
width), refusal wording naming the Esc-then-Enter and two-Esc
sequences, and a display gate for the remove arm. No production
changes, no C3.2, no merge.

## E3 corrective round (Ether, 2026-12-15)

Agent: Ether (E3 corrective round)
Started: 2026-12-15T14:44:27+08:00
Baseline: `a3a1622` (Hana's E3 evaluation, verdict not-yet). Scope is
ONLY the remaining confirmation-presentation defects E3 reproduced:
the predictive fit-gate's divergence from the real inline-viewport
draw, the two misdescribed refusal key sequences, and the ungated
remove arm. Everything E3 verified (B1, B2 disarming, B3, the
destructive ruling, resize/scroll/retained-arm behavior, scope) is
not reopened. No C3.2, no new commands, no generic confirmation
framework, no panel redesign, no merge.

### User prompt (verbatim, E3 corrective round)

ganbatte! Ether! we're almost there

E3 not-yet verdict accepted. Correct the remaining defects against `a3a1622`.

Do not attempt another independent geometry calculation. The previous correction demonstrated that predicted fit and actual rendering can diverge.

### Confirmation contract

Make confirmation authorization depend on successful presentation of the complete essential disclosure through the actual rendering path.

- First press arms the operation.
- Successful rendering of the essential disclosure establishes authorization for that specific armed operation and target.
- Second press executes only with valid disclosure authorization.
- Resize, target changes, confirmation replacement and existing disarming events invalidate stale authorization as appropriate.
- Preserve the existing intentional scrolling exemption after successful disclosure.
- A blocked operation remains non-executing.

Use the actual viewport, clipping and wrapping behavior. Remove the duplicate predictive geometry gate where superseded.

Apply this narrowly to both Ctrl+T connection testing and managed-provider deletion. Include deletion because it exhibits the same reproduced confirmation defect.

Do not introduce a generic confirmation framework or redesign the panel.

### Wording

Use accurate, compact instructions:

- Unknown command: "Esc, then Enter to send literally."
- Streaming: "Esc twice to cancel stream."

Prioritize essential feedback over supplementary text.

### Verification

Reproduce Hana's E3 failures using the real inline viewport geometry, not a full-terminal test frame.

Verify actual rendered disclosure and operation outcomes together, including:

- All three Ctrl+T contexts.
- Provider deletion with file and provider-count assertions.
- Previously failing terminal dimensions.
- Resize between presses, including resize followed by confirmation before another successful draw.
- Target changes and stale authorization.
- Existing disarming and scrolling behavior.

Retain regressions, run the full editor suite and submit CI.

Stop for narrow E4. No C3.2, new commands, unrelated maintenance or merge.

### Revised contracts (E3 round)

- **Presentation-based authorization (replaces the E2 predictive
  gate).** No second geometry calculation: `test_disclosure_fits` /
  `ai_disclosure_area` are removed. Instead, the panel's actual
  draw (`render_ai_panel`) reads back the rows it just rendered
  into the transcript area of the frame buffer — after the real
  composing, wrapping, windowing and clipping of that draw — and,
  when the COMPLETE essential disclosure for an armed operation is
  present in those rendered rows, records a presentation on the
  arm's own state: `test_arm_shown` / `remove_arm_shown`, each
  `Option<(provider name, term width, term height)>` on `AiPanel`
  (the two operations only — no generic framework). The essential
  disclosure checked is the one the context renders: the pinned
  `test_arm_essential` text in the suggestion area and the
  dropdown, the whole transcript arm notice in the plain panel,
  and `press Del again to remove {name} — this cannot be undone`
  for the removal arm in the dropdown.
- **Execution rule.** The second press executes only when a
  presentation is recorded for that exact operation and target
  name at the CURRENT `term_size`. A blocked press executes
  nothing and keeps the arm with the existing local notice
  (enlarge / wait for a draw, then press again). The wholly
  unknown size (`term_size` never seeded — impossible in the real
  app, whose event loop seeds it at startup and draws between
  events; harness-only, as E3 noted) keeps the legacy path.
- **Invalidation.** A presentation is stale, and never executes,
  when: the terminal size differs from the size at presentation
  (resize — including a resize followed by a confirmation press
  before any further draw, since no presentation exists at the
  new size); the arm's target name differs (target change); the
  arm is replaced by the other operation's arm (the dropdown's
  Delete/Ctrl+T handlers already clear the sibling arm — its
  presentation is cleared with it); or any existing disarming
  event clears the arm (its presentation is cleared at the same
  sites). Arming a fresh operation clears any prior presentation
  for it. Scrolling after a successful presentation does NOT
  invalidate (the contracted exemption: the disclosure was
  displayed) — the draw only ever records presentations, never
  clears them.
- **Wording.** The unknown-command mirror is
  `unknown command · Esc, then Enter to send literally` and the
  no-match body line reads `Esc, then Enter to send literally`;
  the streaming mirror leads `Esc twice to cancel stream · …`.
  Both name the actual key sequences (E3 blocker 2). Essential
  instructions stay ahead of supplementary text, as established.

### Checklist (E3 round)

- [x] Reproduce E3's failures at `a3a1622` with rendered-output
  tests at the REAL inline viewport height (`term_size` set to
  the terminal size, frame height = `desired_height()`), in all
  three Ctrl+T contexts, the 20-wide cases, and the remove arm
  - Evidence: ten new `c31_e3_` tests in `tui/src/app/tests.rs`
    run at `a3a1622` — exit 101, **8 failed / 2 passed**, full
    output `/tmp/c31e3-repro.log`. Each failure is the reported
    defect: blind `GET /v1/models` + `POST /v1/chat/completions`
    dispatches in the suggestions at 40×10, the dropdown at
    80×10 and the plain panel at 80×10 (real viewport heights;
    the sanity assertions confirm the charge clause is genuinely
    absent from those frames); the 20×18 invariant broken
    (dispatched with the clause cut); resize-then-confirm before
    any redraw dispatched; Beta's test executed on Alpha's
    presentation; the second Delete removed Beta from ai.toml
    with `cannot be undone` undrawn at 40×10; both refusal
    mirrors missing the real key sequences. The 2 passes are the
    guard tests pinning behavior E3 verified and this round must
    preserve (scrolling exemption, disarm-after-presentation)
- [x] Presentation-based authorization for the Ctrl+T test arm in
  all three contexts; predictive gate removed
  - Where: `tui/src/app/ai_panel.rs` — `AiPanel::test_arm_shown`
    / `remove_arm_shown` (`Option<(String, u16, u16)>`: target
    name + the presenting draw's terminal size);
    `Model::note_disclosure_presentations`, called from all
    three `render_ai_panel` transcript branches (dropdown,
    suggestions, plain) with the rect just rendered, reads the
    rendered rows back from the frame buffer
    (`rendered_area_text`) and records a presentation only when
    the COMPLETE essential disclosure is in them (pinned
    `test_arm_essential` in suggestions/dropdown; the whole arm
    notice in the plain transcript). `ai_test_connection`'s
    second press requires `presentation_authorizes` for the
    armed target at the current `term_size`; a blocked press
    keeps the arm and the existing local notice. The E2
    predictive gate (`test_disclosure_fits`,
    `ai_disclosure_area`) is deleted — no second geometry
    calculation remains. The wholly-unknown-size legacy path is
    kept (harness-only, per E3)
  - Evidence: `c31_e3_suggestions_no_blind_dispatch_at_real_viewport_heights`
    (40×10/80×9/40×9 blocked, zero requests; 80×24 control
    dispatches exactly GET+POST),
    `c31_e3_dropdown_no_blind_dispatch_at_real_viewport_height`
    (80×10 blocked; 80×24 control),
    `c31_e3_plain_panel_no_blind_dispatch_at_real_viewport_height`
    (80×10 blocked; 80×24 control),
    `c31_e3_width_cases_dispatch_exactly_when_the_disclosure_is_drawn`
    (the 20×18 and arm+refusal 20×24 invariants)
- [x] Same authorization for the managed-provider remove arm,
  with file + provider-count assertions
  - Where: `ai_remove_provider` — the second Delete requires a
    `remove_arm_shown` presentation of
    `press Del again to remove {name} — this cannot be undone`
    for that provider at the current size; a blocked press
    keeps the arm and the dropdown and notices locally
  - Evidence: `c31_e3_remove_arm_requires_the_presented_disclosure`
    — at 40×10 (real viewport) the second Delete leaves Beta in
    ai.toml and the provider count at 2; after an 80×24
    presenting draw it removes Beta (file rewritten, count 1,
    Alpha standing)
- [x] Invalidation: resize (incl. confirm-before-redraw), target
  change, confirmation replacement, existing disarming events;
  scrolling exemption preserved
  - Where: presentations are cleared wherever the arm is armed
    (both arming branches), replaced (the dropdown's Delete /
    Ctrl+T handlers clear the sibling arm + its presentation)
    or disarmed (the dropdown disarm block, `ai_dropdown_click`,
    and both `handle_ai_key` disarm sites — the E1/B2 lifecycle
    included); a resize invalidates through the size recorded
    on the presentation (execution compares it with the current
    `term_size`, so a confirm press after a resize but before
    any draw at the new size finds no valid presentation); the
    draw only records presentations, never clears them, so
    scrolling after presentation cannot revoke one
  - Evidence: `c31_e3_resize_then_confirm_before_any_redraw_executes_nothing`
    (shrink and grow directions, incl. the 80×9 no-transcript-row
    draw and re-presentation on growing back),
    `c31_e3_target_change_requires_its_own_presentation`
    (Beta executes only after Beta's own disclosure is drawn),
    `c31_e3_scrolling_after_presentation_keeps_the_authorization`,
    `c31_e3_disarm_after_presentation_still_disarms`
- [x] Wording: unknown / streaming mirrors name the real key
  sequences
  - Where: `ai_panel.rs` — unknown mirror
    `unknown command · Esc, then Enter to send literally`;
    no-match body line `Esc, then Enter to send literally`;
    streaming mirror `Esc twice to cancel stream · commands
    unavailable while streaming` (tail shortened so the whole
    mirror fits one row at the common 78-cell inner width).
    The E1/E2 test assertions that pinned the old mirror text
    were updated to the mandated wording (recorded here, not
    silent)
  - Evidence: `c31_e3_refusal_mirrors_name_the_real_key_sequences`
    (both drawn at the real 80×24 viewport); the updated E1/E2
    refusal tests pass in the full suite
- [x] Complete gev-editor suite, full output captured, cargo's
  own exit code, after `git pull --ff-only`
  - Evidence: `cargo test --manifest-path tui/Cargo.toml` at
    the fix revision, full output `/tmp/c31e3-full.log`,
    **exit 0** — lib 653 passed (643 baseline + 10 new E3),
    bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2,
    doc-tests 0. Targeted `-- c31_`: exit 0, 28 passed. Editor
    only was touched. Two judgment calls on the way: the E3
    resize test's first draft assumed the suggestions context
    presents nothing at 80×10 — the real draw DOES present the
    one-row essential there (E3's own geometry), so the
    no-presentation shrink leg uses 80×9 (no transcript row),
    as E3 reproduced; and the streaming mirror's supplementary
    tail was shortened (`while streaming`) so the mirror fits
    one rendered row at 78 cells instead of wrapping mid-phrase
- [x] Push `cli-daemon-g1` to submit CI; record the run; do not
  poll; stop at awaiting-evaluation for Hana's narrow E4
  - Evidence: push `a3a1622..513d90e` exit 0; CI run 49482866407
    (workflow `test`, head `513d90e`) recorded from one
    `gh run list` check as queued; not polled; not merged to main

E3 corrective round completed: 2026-12-15T14:51:27+08:00.
Status: awaiting-evaluation — Hana's narrow E4 verification of
the confirmation-presentation blocker only. Commits:
reproduction `537623d`, fix `513d90e` (CI-tested head), this
close-out record.

## Independent E4 evaluation (Hana, 2026-12-15)

Agent: Hana (independent narrow E4 evaluation; Ether implemented)
Evaluated: implementation `513d90e`, record `5bf7247`, E3 baseline
`a3a1622`, branch `cli-daemon-g1`. Scope: the presentation-based
confirmation mechanism against the reproduced E3 blockers — rendered
disclosure vs counted requests in all three contexts, provider
deletion with persistence assertions, resize before redraw, resize
round trips, target replacement and disarming, the scrolling
exemption, historical-transcript authorization, unknown-size bypass
reachability, refusal wording, and CI run 49482866407. E1–E3
evidence reused; full matrix not repeated. No production changes,
no C3.2, no merge. Evidence in Hana's folder
`2026-12-15-muse-evaluation-c3-1-e4-slash-commands/` (17 independent
probe tests across three legs — real key/mouse/paste paths, counting
stubs, real inline-viewport frames, deletion file/count assertions;
executor tests re-run only as a second layer).

**Verdict: not-yet — two small reproduced blockers.** The E3
blockers themselves are closed: presentation-based authorization
holds in every probed context, size, resize, target and disarm
path, deletion is gated with persistence intact, and the refusal
wording names the real sequences. What remains is the unknown-size
legacy bypass, which is reachable in a degenerate production case,
and wide-character provider names, which can never confirm.

### E3 blockers verified closed

- **Blind dispatch**: every E3 failing cell now fails closed at
  real inline-viewport height — suggestions 40×10/40×11, 80×9,
  40×9, 80×8, 20×18 and arm+refusal 20×24; dropdown 80×10/80×11/
  80×9; plain 80×10/80×11, 60×10, 64×10 long-transcript, 80×9 —
  zero requests, arm retained (proven per cell by grow to 80×24,
  presenting draw, exact `GET /v1/models` +
  `POST /v1/chat/completions`). Controls dispatch exactly when the
  complete essential disclosure was drawn. The predictive gate
  (`test_disclosure_fits`/`ai_disclosure_area`) is fully removed.
- **Provider deletion**: second Delete at 40×10, 16×10, 80×8,
  80×10 (plus 80×9, 20×18) removed nothing — provider count stayed
  2 and `ai.toml` was byte-identical; blocked arm retained, and
  grow + presenting draw + Delete removed exactly Beta (count 1,
  Alpha standing). Resize before redraw blocks deletion in both
  directions; retargeting Beta→Alpha requires Alpha's own
  presentation; sibling Ctrl+T/Delete replacement invalidates both
  ways. Same-name providers are not constructible through ai.toml
  (duplicates collapse at load), so name-keyed presentation cannot
  be confused that way.
- **Resize / target / disarm / scroll**: shrink or grow before any
  redraw blocks in all three contexts for both operations (zero
  requests/deletions; draw then press executes exactly). Target
  replacement requires the new target's own presentation;
  Enter-select, mouse row-click, form open/close, panel
  close/reopen and every probed disarming key (typing, Esc, Tab,
  Enter, Ctrl+P, Backspace, cursor keys, F1, Space) invalidate
  after presentation; re-arm requires a fresh presentation. The
  scrolling exemption is preserved (present → scroll away →
  dispatch; arm-while-scrolled presents; blocked arm + scroll
  stays blocked). Resize round-trip A→B→A re-authorizes by size
  match only in the no-draw harness — the real event loop redraws
  and re-presents at A before a confirming key, and the recorded
  invalidation contract is size mismatch; likewise presentation
  carrying across a paste context switch at the same size is the
  scrolling-exemption class (disclosure was displayed for that
  target/size; paste is not a disarming event). Every production
  arm assignment pairs with presentation clearing (grep-audited,
  no missed site).
- **Historical transcript text**: no false authorization in any
  probed path — historical complete notice plus Question/Answer
  copies scrolled through after arming, fragments across entries,
  historical drawn before arming with confirm-before-draw,
  paste-switch with historical seeded, clause-containing and decoy
  provider names all dispatched zero. The readback is
  provenance-blind substring matching in source, but any frame
  that authorizes genuinely displays the complete disclosure
  naming the same target, action and charge — a provenance
  concern, not a blind dispatch.
- **Refusal wording**: mirrors name the real sequences and the
  keys verify them — unknown Enter-alone sends nothing, Esc+Enter
  sends exactly 1 POST; streaming first Esc dismisses only, second
  cancels. `Esc twice to cancel stream` survives truncation at
  every probed size including 30×10; the unknown sequence is
  unambiguous at 40×10. Residual observations: the panel header
  still reads `streaming — Esc cancels` beside the correct mirror
  while suggestions are active (pre-existing status line), and
  refusal routes still truncate at transcript=1 / ≤30-wide sizes
  (fail-closed; nothing executes).
- **CI/counts/scope**: run 49482866407 completed **12/12 success**
  at exact `513d90e`; no run at `5bf7247` (`[skip ci]`). Editor
  suite reproduced exit 0 — lib 653 (643+10), bin 7, ai_a7a 5,
  golden 2, highlight 9, state_cli 2, doc 0; executor `c31_e3_*`
  10/10 by name. Scope `a3a1622..513d90e` is 3 files (task file,
  `ai_panel.rs`, `tests.rs`); record task-file-only; no
  Cargo/commands.rs/ai/cli/daemon/config/gevh changes, no C3.2
  surface, not merged into main.

### Remaining blockers (small, reproduced)

**1. The unknown-size authorization bypass is reachable in
production, in the degenerate 0×0-winsize case.**
`presentation_authorizes` returns true when `term_size == (0,0)`
(probe: arm + confirm at (0,0) dispatched GET+POST with no draw;
partial zeros (0,24)/(80,0) fail closed). Production trace: raw
mode fails without a tty and a `terminal::size()` error exits
before the loop, so an unseeded size never handles keys — but
crossterm's unix size is TIOCGWINSZ and returns Ok((0,0)) for a
tty/pty whose winsize is literally 0×0 (e.g. a pty allocated
without a size); the loop then runs and Ctrl+T twice dispatches
with no disclosure ever rendered. Windows never returns (0,0).
The contract's "impossible in the real app" is therefore
overstated by that case. Fix shape: delete the legacy bypass
(harness tests relying on it seed `term_size`).

**2. Wide-character provider names can never confirm.** With
provider name `模型服务商甲` at 80×24, the essential disclosure is
fully drawn, but the frame buffer's continuation cells space the
glyphs in the readback (`模 型 服 务 商 甲`), the substring never
matches, and confirmation dispatched zero requests. By the same
mechanism such a provider can never confirm connection test or
removal — fail-closed, so no blind dispatch, but successful
rendering does not establish authorization as the contract
requires. Fix shape: normalize readback and essential text
consistently (e.g. drop continuation-cell spaces, or compare
against cell symbols).

Status: awaiting Jo's acceptance and a narrow corrective round for
these two blockers only. No production changes, no C3.2, no merge.

## E4 corrective round (Ether, 2026-12-15)

Agent: Ether (E4 corrective round)
Started: 2026-12-15T15:31:36+08:00
Baseline: `4256d82` (Hana's E4 evaluation, verdict not-yet).
Scope is ONLY the two blockers E4 reproduced: the unknown-size
authorization bypass and wide-character provider names that can
never confirm. Everything E4 verified closed (the E3 blind-
dispatch cells in all three contexts, deletion gating with
persistence, resize/target/sibling/disarm invalidation, the
scrolling exemption, historical-text provenance, refusal
wording, CI 49482866407 12/12, lib 653) is not reopened, E4's
non-blocking observations are not pursued, and there is no
general UI hardening, no C3.2, no new commands, no registry
changes, no new dependency and no merge.

### User prompt (verbatim, E4 corrective round)

E4 not-yet verdict accepted.

Address only the two reproduced blockers at `4256d82`.

1. Remove the unknown-size authorization bypass. Confirmation must fail closed without valid presentation evidence. Update legacy tests to establish valid authorization rather than preserve a production exception for their convenience.
2. Correct frame-buffer text reconstruction for wide-character continuation cells. Verify ASCII, Chinese and mixed-character provider names for both connection testing and provider deletion.

Retain regression tests, run the full editor suite and submit CI.

Stop for targeted verification of these two fixes only. Do not reopen previously verified contracts, pursue non-blocking observations or expand scope into general UI hardening.

No C3.2 or merge.

### Revised contracts (E4 round)

- **Fail closed at unknown size.** `presentation_authorizes`
  loses its `term_size == (0, 0)` legacy bypass: with no
  recorded presentation for the armed operation and target at
  the current size, the confirming press executes nothing —
  for the Ctrl+T connection test and for managed-provider
  deletion alike. A 0×0-winsize pty (E4's production trace)
  therefore behaves like every other unpresented state: arm,
  notice, no execution. There is no production exception for
  test harnesses. The legacy a6g/a6gc tests that armed and
  confirmed with no draw (and so silently relied on the
  bypass) are updated to establish valid authorization the
  real way — seed `term_size` and make a real draw that
  presents the disclosure — with their original assertions
  intact and unweakened. Test convenience is not a reason for
  a production bypass.
- **Readback skips continuation cells.** ratatui's
  `Buffer::set_stringn` resets the cells a wide grapheme
  covers, and a reset cell's symbol is a space — so
  concatenating every cell's symbol spaced wide glyphs apart
  (`模 型 服 务 商 甲`) and the essential-disclosure substring
  never matched. `rendered_area_text` now tracks the display
  width of the symbol it just emitted (via the already-imported
  `unicode_width`) and skips that many following cells — the
  continuation cells — reconstructing the text from actual
  grapheme symbols only. No new dependency; no change to what
  is rendered, only to how the rendered buffer is read back.

### Checklist (E4 round)

- [x] Reproduce both blockers at `4256d82` with failing
  regression tests (unknown size: arm + confirm at
  `term_size (0,0)` with no draw dispatches / removes;
  wide-char: Chinese and mixed names at 80×24 never confirm)
  - Evidence: five new `c31_e4_` tests in
    `tui/src/app/tests.rs` run at `4256d82` — exit 101,
    **4 failed / 1 passed**, full output
    `/tmp/c31e4-repro.log`. Unknown size: the second Ctrl+T
    dispatched `GET /v1/models` + `POST /v1/chat/completions`
    with no draw, and the second Delete removed Beta from
    ai.toml. Wide-char: the ASCII iteration (Alpha/Beta)
    passed inside both matrix tests; `模型服务商甲` then failed
    each — zero requests at 80×24 despite the drawn charge
    clause, and the removal never landed. The 1 pass is the
    guard pinning that a wide-char name at an undrawn size
    (80×10 test / 40×10 removal) stays fail-closed
- [x] Blocker 1: remove the unknown-size bypass from
  `presentation_authorizes`; both operations fail closed
  without presentation evidence
  - Where: `tui/src/app/ai_panel.rs` —
    `presentation_authorizes` is now exactly the recorded-
    presentation match (target name + current `term_size`);
    the `term_size == (0, 0)` early-true and its "impossible
    in the real app / harness-only" comment are deleted and
    the doc comment records the fail-closed rule and E4's
    0x0-winsize reachability. Both call sites
    (`ai_test_connection`, `ai_remove_provider`) inherit it
    unchanged — one gate, no per-operation exception
  - Evidence: `c31_e4_unknown_size_never_authorizes_the_connection_test`
    and `c31_e4_unknown_size_never_authorizes_provider_removal`
    (arm + confirm at (0,0) with no draw: zero requests, Beta
    still in ai.toml, count 2, blocked notice posted)
- [x] Blocker 1: update the legacy no-draw arm tests to
  establish valid authorization via a real presenting draw,
  original assertions intact
  - Where: `tui/src/app/tests.rs` — with the bypass removed,
    the full suite failed in exactly the five tests that had
    armed and confirmed with no draw, and no others
    (653 passed / 5 failed at that point). Each now inserts
    `c31_e3_draw(80, 24)` — seed `term_size`, draw at the
    real inline viewport height — plus an assertion that
    the drawn frame contains the disclosure, between arming
    and confirming: `a6g_remove_arms_then_removes_through_the_management_layer`,
    `a6g_remove_of_the_selected_provider_blocks_the_session`,
    `a6g_connection_test_discloses_then_reports_both_steps`,
    `a6gc_delete_arm_shows_in_the_dropdown_and_navigation_keeps_it`
    (draw placed after the wander, arm and target intact),
    `a6gc_ctrl_t_without_the_dropdown_tests_the_active_provider`.
    Every original assertion in the five is unchanged; the
    only additions are the draw and the presentation
    assertion
  - Evidence: the five pass in the complete suite below
- [x] Blocker 2: fix `rendered_area_text` to skip
  wide-character continuation cells; verify ASCII, Chinese
  and mixed-character names for connection testing and
  provider deletion, plus a constrained-size wide-char case
  still failing closed
  - Where: `tui/src/app/ai_panel.rs` —
    `rendered_area_text` tracks the display width of each
    emitted symbol (`UnicodeWidthStr::width`, already a
    dependency and already imported into the module) and
    skips that many following cells, so the readback is the
    concatenation of actual grapheme symbols only. Nothing
    about rendering changes; only the readback. No new
    dependency
  - Evidence: `c31_e4_wide_character_names_confirm_after_presentation`
    (Alpha / `模型服务商甲` / `模型Mix甲`: arm in the dropdown,
    80×24 draw, second Ctrl+T dispatches exactly
    `GET /v1/models` + `POST /v1/chat/completions` for each)
    and `c31_e4_wide_character_names_remove_after_presentation`
    (Beta / `模型服务商甲` / `模型Mix甲`: arm, 80×24 draw,
    second Delete removes exactly that provider — file
    rewritten, count 1, Alpha standing);
    `c31_e4_wide_character_name_still_fails_closed_when_undrawn`
    (Chinese name, test at 80×10 and removal at 40×10 real
    viewport: zero requests, nothing removed)
- [x] Complete gev-editor suite, full output captured,
  cargo's own exit code, after `git pull --ff-only`
  - Evidence: `cargo test --manifest-path tui/Cargo.toml`
    at the fix revision, full output `/tmp/c31e4-full.log`,
    **exit 0** — lib 658 passed (653 baseline + 5 new E4),
    bin 7, ai_a7a 5, golden 2, highlight 9, state_cli 2,
    doc-tests 0. Targeted `-- c31_e4_`: exit 0, 5 passed.
    Editor only was touched
- [x] Push `cli-daemon-g1` to submit CI; record the run; do
  not poll; stop at awaiting-evaluation for Hana's targeted
  E5 verification of these two fixes only
  - Evidence: push `4256d82..0661fdc` exit 0; CI run
    49489489112 (workflow `test`, head `0661fdc`) recorded
    from one `gh run list` check as queued; not polled;
    not merged to main

E4 corrective round completed: 2026-12-15T15:36:47+08:00.
Status: awaiting-evaluation — Hana's targeted E5 verification
of these two fixes only. Commits: reproduction `c1c584a`,
fix `0661fdc` (CI-tested head), this close-out record.

## Independent E5 evaluation (Hana, 2026-12-15)

Verdict: **accept**. Targeted verification of the two E4 blockers
only at implementation `0661fdc` (record `34d432b`); E1–E4
evidence reused for closed contracts, non-blocking observations
not pursued.

**1. Unknown-size bypass removed.** `presentation_authorizes` is
now exactly a name+size match with no `(0,0)` exception, and both
execution sites (connection test, provider removal) go through it.
Independent probes: Ctrl+T arm+confirm at `(0,0)` with no
presentation dispatched zero requests in suggestions, dropdown
and plain contexts; partial zeros `(0,24)`/`(80,0)` zero;
presented at 80×24 then `term_size=(0,0)` confirm zero, arm
retained. Deletion second Delete at `(0,0)`, `(0,24)`, `(80,0)`
and stale-to-`(0,0)`: provider count stays 2 and `ai.toml`
byte-identical in every case. Recovery intact: arm at `(0,0)`,
then real size + presenting draw + confirm dispatches exactly
GET+POST in all three contexts; the retained deletion arm removes
exactly Beta after a presenting draw.

**2. Wide-character reconstruction correct.** Provider names
`Alpha`, `模型服务商甲`, `Alpha模型Beta`, `模型 Mix 甲`, `🚀模型`
and `Cafe`+combining-acute+`模型` all loaded exactly. Displayed
disclosure (80×24 and constrained 40×24) confirms exactly
GET+POST for every name; undisplayed (dropdown 80×10) zero
requests, arm retained. Non-ASCII deletion: 40×10 undrawn blocked
(count 2, file byte-identical), 80×24 presented removes exactly
the target with Alpha standing. Fragment cells at 20×18, 24×15,
30×10, 16×24 and 20×24 dispatch iff the complete disclosure is
drawn — continuation-cell skipping assembles no authorization
from truncated fragments. Source audit: per-row continuation
counter from each symbol's unicode-width, width-0 symbols eat no
following cell, counter resets per row.

**3. Five legacy tests intact.** The whole `tests.rs` diff
`4256d82..0661fdc` has zero deleted lines; each legacy change is a
pure insertion (an 80×24 presenting draw plus one new assertion
that the drawn text contains the disclosure) before the confirming
press, and deleting the added block yields byte-identical
pre-round functions (assert counts 7/7, 5/5, 3/3, 4/4, 6/6).
Nothing weakened, removed or reordered. The five legacy tests and
five `c31_e4_*` regressions pass by name (10 passed, exit 0).

CI run 49489489112 completed 12/12 success at exact `0661fdc`; no
run at record `34d432b`. Editor suite reproduced exit 0, lib 658
(653+5). Scope `4256d82..0661fdc` is 3 files (+400/−12), record
task-file-only; no Cargo/ai/cli/daemon/config/gevh changes, no
C3.2 surface, not merged into `main`.

Status: awaiting Jo's acceptance. No production changes, no
C3.2, no merge.

## Closure (2026-12-15)

Agent: Ether
Closed: 2026-12-15T16:00:23+08:00

### Jojo's direction (verbatim)

> C3.1 is accepted at implementation revision `0661fdc`,
> following Hana's E5 accept verdict at `5cb44b2`.
>
> Close and archive C3.1 through Flowork.
>
> Preserve all implementation contracts, revised network
> contract, five evaluation rounds, corrective records,
> regression evidence and deferred observations.
>
> Record CI 49489489112: 12/12 successful. Complete editor
> library suite: 658 passed, baseline 615.
>
> Preserve the presentation-based confirmation invariant as
> an engineering requirement for future interactive controls.
>
> No additional fixes, polishing, C3.2 implementation or
> merge into main. Stop after closure.

### Acceptance record

- **C3.1 — command discovery and dispatch — is ACCEPTED by
  Jojo (2026-12-15)** at implementation revision `0661fdc` on
  `cli-daemon-g1`, following Hana's independent E5 accept
  verdict (E5 section above, at `5cb44b2`).
- The full record is preserved in this file: the source
  assessment and implementation contracts (recorded before
  production changes), the checklist, and all five evaluation
  rounds with their corrective rounds —
  E1 (B1 strict single-slash resolution, B2 Ctrl+T
  confirmation lifecycle, B3 revised network contract, B4
  visible feedback, and Jojo's destructive-command ruling for
  `/clear`) and its corrective round;
  E2 (the constrained-size feedback blocker) and its
  corrective round (front-loaded essential wording and the
  predictive dispatch gate);
  E3 (the predictive gate's divergence from real
  inline-viewport geometry, the refusal-mirror wording, and
  the ungated remove-arm) and its corrective round
  (presentation-based authorization replacing the predictive
  gate, remove-arm parity, real-sequence wording);
  E4 (the reachable unknown-size (0,0) bypass and
  wide-character names unable to confirm) and its corrective
  round (bypass removed, fail-closed; frame-buffer readback
  skipping wide-character continuation cells; the five legacy
  no-draw arm tests updated to establish real authorization
  with their original assertions intact);
  E5 (targeted accept of the two E4 fixes).
  Each corrective round reproduced its blockers with failing
  regression tests before fixing them; those tests are
  retained in the suite.
- **Revised network contract (B3), as accepted:** the
  existing model selector's GET /models discovery request is
  allowed and its behavior unaltered; local commands must
  not themselves initiate chat completions, create AI turns,
  enter conversation history, or produce AI turn records.
  Requests are counted by method and endpoint, distinguishing
  model discovery (GET) from chat dispatch (POST). The
  original implementation's "zero provider requests" claim
  stands corrected in the E1 corrective record, not silently
  edited.
- **CI record:** run 49489489112 at exact `0661fdc`
  completed **12/12 successful** (Hana's E5 record). No run
  exists at the E4 record commit `34d432b` or at these
  closure commits (`[skip ci]`).
- **Suite record:** complete editor library suite at
  `0661fdc` — **658 passed**, against the pre-C3.1 baseline
  of **615** (+43 across the implementation and the four
  corrective rounds: 631 → 637 → 643 → 653 → 658); full
  editor suite exit 0 at each stage, recorded in the rounds
  above.

### Deferred observations — preserved, not begun

As recorded in the E1–E4 sections; none is acted on here and
none blocks acceptance:

- **Deferred to C3.2 (Jojo's ruling, E2 round):** the
  exact-first Enter concern (a latent trap once the registry
  grows prefix-sharing nested paths or aliases — highlighted-
  first-when-navigated recommended at that point, with a
  guard test) and the nested-path concerns (repeated-slash
  discovery vs strict resolution; malformed-spec
  normalization in `names()`), unreachable in the production
  registry.
- E1 non-blocking findings: PageUp/PageDown (and likely
  wheel) scroll the transcript behind the suggestions; the
  proposal-preview wording is wrong while command mode owns
  Enter/Esc; the registry has no duplicate/shadowing
  validation (a guard is worth adding before C3.2 grows the
  table); case handling is `to_lowercase`, not full case
  folding; multi-word description search is API-only; the
  suggestions branch does not clear `dropdown_hits` (stale
  hits are inert).
- E2 non-blocking findings: limitations of the keyless stub
  (stored-auth discovery GET not probed; permitted either way
  under the revised contract) and TestBackend rendering
  rather than a real terminal.
- E3 secondary feedback gaps (no dispatch): residual refusal
  truncations and mirror placement at the smallest sizes, as
  recorded in the E3 section; the plain-panel whole-notice
  over-block was noted as fail-closed and by contract.
- Degenerate-size note from the implementation: at terminal
  heights where the panel has no transcript row (e.g. 30×6)
  suggestions render nowhere — the pre-existing case the
  switcher dropdown shares.
- Binary-size delta for the implementation (+11,960 bytes)
  was verified arithmetically in E1, not rebuilt.

### Standing engineering requirement — presentation-based confirmation

Recorded by Jojo's direction at this closure as a
requirement for future interactive controls, not only a
summary of C3.1:

- **Confirmation authorization must derive from successful
  presentation of the complete essential disclosure through
  the actual rendering path.** A first press arms an
  operation; only a draw that actually renders the complete
  essential disclosure (charge, irreversibility, or the
  equivalent essential consequence) for that specific
  operation and target authorizes the confirming press.
- **Never from predicted geometry.** No independent
  fit/size calculation may stand in for presentation — the
  E2 predictive gate demonstrably diverged from the real
  inline-viewport draw, twice.
- **Never with an unknown-state bypass.** Confirmation fails
  closed without presentation evidence; an unknown size or
  any other unknown state is not an authorization, and no
  production exception may be kept for test convenience —
  tests establish real authorization instead.
- Resize, target change, confirmation replacement, and the
  established disarming events invalidate stale
  authorization, as implemented and verified in the E3/E4
  rounds (with the intentional scrolling exemption after
  successful disclosure preserved).

### What follows

- `cli-daemon-g1` is **NOT merged into main**.
- C3.2 (settings panel) is not begun; it awaits Jojo's own
  task brief. The exact-first and nested-path concerns above
  are deferred to C3.2, when the registry actually grows.
- No additional fixes or polishing were made in this
  closure; production code is untouched by the closure
  commits.

Status: **done — accepted by Jojo 2026-12-15, closed and
archived.**
