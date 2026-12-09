# A8G — Final integration and acceptance (record)

**ACCEPTED by Jojo 2026-12-08** — the original A8 integration
baseline is CLOSED at final tip `cb0b6ff`.

**Status: COMPLETE + STAGED** on `wip/a8g-checkpoint` and
`windows-w5-verify` for Jojo's review. A8 is feature-complete
pending Jojo's acceptance. No new features were built in this
checkpoint — it is integration, verification, measurement, and
documentation only. A8h/A8i were recorded in the plan as
PLANNED ONLY (amendment 4); nothing of them is implemented or
scaffolded. A9 not begun.

Baseline: `0d3bd0e` (A8f, accepted; Windows manual verification
passed). Baseline counts: grand total **1228** Linux / expected
Windows **1225**.

Commits (logical steps, each pushed as WIP when it landed):

1. `6840867` — logging parity + redaction verification (tests) and
   the final `--help` stdin line.
2. `3137858` — the clean-home end-to-end sequence test.
3. (docs) — this record, `A8-MANUAL-VERIFICATION.md`, and plan
   amendment 4.

---

## 1. Research-logging parity — verified

The CLI's `--log` path (A8b follow-up) and the editor's logging
were verified at parity over the properties that define the
feature:

- **Same machinery, same records.** Both hosts create the logger
  through gev-ai's `AiLogger::create`, resolve the directory
  through `ailog::resolve_log_dir` (`GEV_AI_LOG_DIR` beats
  `ai.toml`'s `log_dir`), register credential values for
  scrubbing, record a host-assembled `session_start`, and attach
  the logger to the same `Session`. Every later record —
  `turn_start`, `request_start`, `request_end`, `turn_end` — is
  emitted by the shared Session/ailog code, so the record shapes
  are identical by construction. The A8g tests assert the same
  event-kind set over a CLI session and over an editor-shape
  session (below), each line a timestamped, session-stamped JSON
  object.
- **Same opt-in rule, host-appropriate form.** The editor logs
  when a log directory is configured (its standing ai.toml/env
  opt-in, unchanged). The CLI logs ONLY with `--log` (Jojo's A8b
  directive: no log or session records by default) — with the
  flag and no directory configured it notes the fact on stderr
  and asks unlogged, the editor's stays-off behaviour. The A8g
  sequence re-pins the negative: model flows write no log, and a
  default ask after two `--log` runs adds no third session.
- **One asymmetry, noted and assessed (not a gap).** The editor
  registers EVERY configured provider's key with the logger;
  the CLI registers the turn's resolved key. A CLI ask process
  only ever resolves its own turn's credential — no other
  provider's key value is read or present in the process — so
  the only way another key could reach a CLI log is as text the
  user themselves supplied (question/document), which opt-in
  research logging records as content by design. The editor,
  holding all providers live, registers all of them. Assessed:
  sound for both hosts' actual exposure.
- **Shared log root (plan B5).** Both hosts write
  `<log_dir>/<YYYYMMDD-HHMMSS>-<id>/` sessions under the one
  directory; the CLI's `session_start` names `"host": "gev-cli"`
  and the editor's carries its file block; both stamp
  `gev_version`.

## 2. Redaction verification — PASS

Dedicated end-to-end proof, seeded canary credentials, whole-log
byte search. Method: the canary is the provider's REAL
stored/resolved key (so it is genuinely used for auth), and is
additionally embedded in a question and in a `--file` document,
as a user might paste it. After the runs, EVERY file in the
produced log trees (all `events.jsonl`, all `payloads/*`) is
byte-searched for the canary.

- **CLI** (`cli/tests/cli_ask.rs`:
  `a8g_log_redaction_verified_across_ask_document_and_model_flows`):
  model status/list over the canary home (no key printed, no log
  written), a `--log` ask with the canary in the question, a
  `--log --file` ask with the canary in the document, then an
  unlogged ask. Verdict: canary absent from every log byte;
  `[redacted]` markers present (the scrub acted — the content
  was recorded with the secret replaced, not silently dropped);
  `session_start` records `key_present: true` and never a value.
- **Editor shape** (`ai/tests/ai_session.rs`:
  `a8g_logger_redacts_the_key_from_events_and_payloads`): the
  A5e host pattern — host-created logger, key registered,
  host-assembled `session_start`, a document-backed turn with
  the canary in the question. Verdict: same — canary absent from
  events and payloads, `[redacted]` present, kind set as above.
- **No redaction gap was found**; no fix was needed. The
  scrubbing that A6 built (`AiLogger::add_secret`, event-line
  and payload scrub with `redactions` accounting) is now proven
  at the integrated tip for both hosts.

## 3. Clean-home end-to-end verification

`cli/tests/cli_delegate.rs`: `a8g_clean_home_end_to_end_sequence`
— one home, the whole surface in order, against the blocking
stub with a fake sibling companion: clean-home refusal (exit 1,
zero requests) → the viewer's state triple seeded → two
providers staged through the shared management layer → ask
(Alpha's bearer on the wire) → `model list` / `model` status →
`model use Cli Beta` → ask (Beta's bearer) → the editor's own
resolution assembly (`load_from` + `merged_with_state` +
`resolve_for_use`) reading the CLI's switch back as Cli Beta
(interoperability CLI → editor; the editor → CLI direction is
covered by the A8e binary tests over editor-staged homes) →
`open` delegation argv-verbatim → pipe as question → pipe as
document → `--file` → a `--log` run whose log tree contains
neither credential → the viewer triple
(`preset`/`compact`/`comments`) intact after every write
(cross-process state preservation at the integrated tip).

The human form of this sequence is
[A8-MANUAL-VERIFICATION.md](A8-MANUAL-VERIFICATION.md) — Jojo's
optional Windows re-run, including the W2
removal-while-panel-open exercise and the log redaction check.

## 4. Cross-platform integration + dependency boundary

- Full four-package suites green on Linux at this tip (§6);
  CI on the staging push covers windows-latest + ubuntu-latest
  (run reported at the foot of this record).
- **Boundary enforcement, proven locally three ways.** (a) The
  workflow's two closure steps pass on the real trees: neither
  gev-ai's nor gev-cli's resolved closure contains rrg, gev
  (editor), ratatui, syntect, or any tree-sitter crate (gev-ai
  also excludes crossterm; gev-cli's one approved exception).
  (b) Negative: the same grep pattern run over rrg's own tree
  MATCHES (`rrg`, `tree-sitter`, `tree-sitter-language`, …) —
  the pattern bites a forbidden closure when one is present.
  (c) Failure mode: the step body run as a plain script (as CI
  runs it) with an unresolvable manifest aborts with cargo's
  exit 101 before any grep — `set -euo pipefail` + the
  command-substitution assignment means a `cargo tree` failure
  fails the step (Jojo's A7 correction; there is no `|| true`
  anywhere in the workflow).

## 5. Measured footprints (release, this machine, at this tip)

Method: `cargo build --release` per package into the shared
target dir; sizes are the built binaries' byte counts.
Dependency closures: `cargo tree -p <pkg> --prefix none
--edges normal`, unique name+version lines, the package itself
excluded — the A7/A8 full-resolution method (it reproduces
A8a.1's recorded 158 for gev-ai exactly).

| Binary | Package | Size (bytes) | External closure |
|---|---|---:|---:|
| `gev` | gev-cli | 9,398,240 | 177 |
| `gev-editor` | gev (tui) | 53,656,880 | 315 |
| `rrg` | rrg (root) | 44,583,168 | 81 |
| — (library) | gev-ai | — | 158 |

`gev` is byte-identical in size to A8f's measurement (this
checkpoint changed one help line and tests only). The Lite
property stands: gev's closure is gev-ai's plus the crossterm
stack — no editor, no rrg, no tree-sitter.

## 6. Counts (Linux, decomposed; all suites green)

| Package | Lib/bin unit | Integration | Total |
|---|---:|---:|---:|
| rrg (root) | 195 | 64 | 259 |
| gev-editor (tui) | 533 | 18 | 551 |
| gev-ai (ai) | 285 | 22 | 307 |
| gev-cli (cli) | 70 | 44 | 114 |
| **Grand total** | | | **1231** |

Baseline 1228 → **1231** (+3, all A8g verification tests:
`a8g_log_redaction_verified_across_ask_document_and_model_flows`,
`a8g_logger_redacts_the_key_from_events_and_payloads`,
`a8g_clean_home_end_to_end_sequence`). Expected Windows:
**1228** (the standing −3 platform delta lives in gev-ai's
lib). Goldens untouched (golden suite 2/2; working tree clean
of golden changes). PTY smoke re-run at this tip against the
release gev-editor: **67/67** (log in `~/workspace/a8g-smoke/`).

## 7. Docs / final help; grammar reconciliation

- `gev --help` is final: the ask forms, the one stdin line
  (A8g's only help change — piped text is the document, or the
  question when no question is given), `--log`, `--file`,
  `--provider`, `--model`, `open`, `new`, `model`, `--version`,
  and the EXIT CODES line (kept per Jojo's A8b ruling: "keep it
  for now"). The terse pin was re-based 15 → 16 lines for the
  stdin line, named in the test.
- `gev model --help` is final as shipped at A8e (the five
  forms); unchanged in this checkpoint.
- gev-editor's help/grammar: reviewed, UNCHANGED (plan B6 —
  the editor invoked directly behaves exactly as before A8).
- **Divergences between the plan text and what shipped, named
  (each was a Jojo ruling recorded at its checkpoint; the plan
  text is NOT silently rewritten):**
  1. §5.2's full `gev config` surface → the minimal `gev model`
     set; `config` removed entirely (A8e revision; plan §9
     carries the revision note).
  2. R5 #1's `gev ask` override → removed (Revision 2
     amendment); that amendment's `--` delimiter → removed in
     turn (A8b correction 2). No override exists: the path-like
     guard rejects with the `gev open` hint, full stop. R3.2
     re-examined against hands-on use at A8g: the rule stands
     as shipped — Jojo exercised it throughout A8 verification
     and kept it by explicit decision.
  3. A8f's plan sketch for snapshot consistency (mtime/length
     re-check, one retry, named refusal) → superseded by Jojo's
     A8f acceptance bars: one captured snapshot serves both
     extraction and NEED (same bytes by construction, stronger
     than the sketch). Recorded in A8F-RECOVERY.md.
  4. CLI research logging's opt-in: the plan's "the existing
     opt-in via ai.toml/env" → shipped as the dedicated `--log`
     flag (A8b follow-up, Jojo's directive); the log DIRECTORY
     still resolves via ai.toml/env in both hosts.
  5. The plan's A8-MANUAL-VERIFICATION contents list mentioned
     "two providers → editor/CLI switching" — covered by §3's
     sequence and the manual doc's sections 2–3.

## 8. Final security assessment

Each item: **verified** (evidence at this tip) or **open**.

| # | Item | Status |
|---|---|---|
| 1 | W1 (stale panel snapshot resurrecting removed providers) | **Verified closed** (A7f.2 reload-and-reconcile; suites green at tip) |
| 2 | W2 (send-time freshness, six fields, both hosts) | **Verified closed** (A8d gates; zero-request refusal pins green). Residual windows stand as documented non-guarantees: the check-to-send race and the mid-turn NEED redispatch window — accepted, stated in A8D-RECOVERY.md |
| 3 | Rejected selected provider blocks; no silent substitution | **Verified** (engine-level refusal; cli_ask + ai_session pins green) |
| 4 | Removal blocks name-scoped; lift only via repair or explicit selection | **Verified** (A6f/A7f pins; A8e `use` lift pin green) |
| 5 | Credential origin binding (shared `endpoint_origin`; remote HTTP = InsecureDestination; stored-auth max_redirects(0)) | **Verified** (A6 pins green at tip) |
| 6 | Plaintext storage only with explicit consent as a required API parameter | **Verified** (A6e/A6g pins; CLI add/key flows pass through `store_key_with_consent`) |
| 7 | Failure classes distinct; only ABSENT credentials prompt | **Verified** (A6g/A8b pins green) |
| 8 | A8d freshness gates compose with A7f.2 reconcile; unreliable fresh state fails closed | **Verified** (A8d pins green) |
| 9 | Piped content never consumed as a prompt/confirmation answer | **Verified** (A8f pin: prompts sit behind the both-terminals `interactive()` gate; the pipe-as-answer test green) |
| 10 | Snapshot consistency: extraction and NEED serve the same captured bytes | **Verified** (A8f mutating-fake-rrg pin green) |
| 11 | Invocation-local `--provider`/`--model` never persist, never fall back | **Verified** (A8f pins: state bytes unchanged; blocked/unknown refuse with zero requests) |
| 12 | No logging by default (CLI); editor logging unchanged | **Verified** (§1; A8b + A8g pins green) |
| 13 | Credential redaction in research logs, both hosts | **Verified** (§2 — this checkpoint's canary proof) |
| 14 | Credentials never accepted as CLI arguments, never printed | **Verified** (no such argument exists; model status/list show references only — A8g sequence asserts no key in list output) |
| 15 | Dependency boundary: gev links no rrg/tree-sitter; gev-ai boundary intact | **Verified** (§4 — CI steps + local negative checks) |
| 16 | OpenRouter `usage` field host gate retires once live cost-without-field is confirmed | **CLOSED (A8g follow-up, 2026-12-08)**: Jojo ran the live check on Windows (through his proxy, `nvidia/nemotron-3.5-lightning:free`) — a streaming request without the field returned a final usage chunk carrying tokens and `"cost":0` with full `cost_details`. Gate and field both deleted; the builder pin flipped to assert absence for openrouter.ai too. Evidence recorded as the Resolution in A8E-RECOVERY.md's GROQ-USAGE-FIX section |
| 17 | CLI logger registers the turn's key only (editor: all keys) | **Verified with note** — assessed in §1: sound for the CLI's actual exposure |

No other open items found. Nothing structural was silently
fixed in this checkpoint; item 16 was reported for Jojo's
decision and has since been **closed** by the A8g follow-up
(see the table above).

The standing pre-release proxy question (tests-only vs
production transport, open since A6) is likewise
**RESOLVED** by Jojo's Windows experiment (2026-12-08),
record-only, no code changed: the same gev build, two
terminals — with no proxy env vars set, an OpenRouter ask
failed with "timeout: connect"; with `HTTP_PROXY` /
`HTTPS_PROXY` set to his local proxy, the identical ask
succeeded. Conclusion: the production transport honours
the standard proxy env vars; proxy stripping is
tests-only. With item 16 closed and this question
resolved, acceptance itself is the only remaining open
item.

## 9. What A8 leaves standing

A8 is feature-complete pending Jojo's acceptance: the
lightweight `gev` (ask, pipes/files, `gev model`, delegation,
`--log`), gev-editor, and rrg share one configuration, one
credential store, and one state file. Next, per Jojo's
resequencing (plan amendment 4): **A8h** (command generation)
is planned first, then **A8i** (selection-based AI editing),
then **A9** packaging. The crates.io hold (until gev AI
Phase 2) is untouched.
