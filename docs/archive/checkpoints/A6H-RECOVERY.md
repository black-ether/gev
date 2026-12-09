# A6h Recovery — Independent Host Proof (A5e-style)

Status: IMPLEMENTED + STAGED @ `c584438` (proof) + this docs commit, on
`windows-w5-verify` and `wip/a6h-checkpoint` (same tip). Baseline was
`3938ed3` (A6g completion follow-up 5). **A7 (crate extraction) NOT begun.**
Awaiting Jojo's Windows suite run + review.

## What A6h is

One new integration test file, `tui/tests/ai_host_proof.rs` (5 tests), whose
host drives ONLY the public engine/management surface — `gev::manage`,
`gev::ai_engine`, the `gev::ai` engine facade, and `gev::state` — against
temp config homes and local stub HTTP servers. The file never names
`gev::app`, a panel/Model type, ratatui, or crossterm; the target compiles
and runs with no editor or panel component initialized. That import
discipline is the proof property, stated in the file's header.

**No production code was changed.** The diff against `3938ed3` is the test
file plus this document. Every operation the matrix needs was already
reachable through the public surface — there is no missing-surface finding
and no A6h production fix.

## Proof matrix — results (all passing, Linux, first-hand)

1. **CRUD** (`second_host_drives_the_full_management_lifecycle`): two
   providers added through `manage::add_provider` — "Host Alpha" (Stored,
   credential id from `manage::generate_credential_id` → `host-alpha-main`)
   and "Host Beta" (Env). Alpha's model edited; Beta converted Env → Stored
   by `edit_provider` (auth + generated credential id, `host-beta-main`);
   Beta removed at the end (`remove_provider`), leaving Alpha effective.
2. **Selection**: `manage::select_provider` lands the pick in state;
   the model pick is written through the state transaction surface
   (`state::transact_state_with` + `StateOp::SetAiModel` — the same state
   the panel's picks land in, so model selection is NOT panel-owned);
   `AiProviders::resolve` over the host-assembled merged set (file +
   state fallbacks + threaded selection blocks, the `send_path_cfg`
   assembly manage's own tests use) resolves exactly Alpha with the picked
   model (`stub/alpha-9`) beating the definition's model.
3. **Credentials**: `manage::setup_credential` under the file backend —
   `PlaintextConsent::Withheld` → `Refused(PlaintextNotApproved)` and the
   store reads back **absent** (security case d); `Approved` → `Complete`.
   Retrieval via `installed_store` + `resolve_provider_key_live` returns
   the key for Alpha only; converted Beta (no key stored) reads
   `CredentialAbsent`. Alpha's definition also names a decoy env var that
   IS set — the stored resolution returns the stored key, never the decoy.
4. **Model discovery**: `list_models_stored` against the stub returns its
   two model ids; the stub's `/models` request head carries
   `Authorization: Bearer <stored key>`.
5. **Authenticated request**: a `Session` (hand-rolled empty
   `HostDocument`, clean-host rendering of committed Finals only) sends to
   the stub; the stub's `/chat/completions` head carries the stored key;
   the committed Final is the stub's answer.
6. **Restart persistence**: session and store dropped; host rebuilt from
   the temp home's files alone (fresh `installed_store`, fresh resolve) —
   pick, model override, and credential all survive; retrieval and a
   second authenticated request repeat, both chat requests bearing the key.
7. **Security cases** (own tests):
   - (a) **Origin mismatch** — key stored bound to stub A's origin,
     provider pointing at stub B: resolution returns `OriginMismatch`, the
     send refuses with `Refusal::OriginMismatch`, and BOTH stubs record
     zero requests.
   - (b) **No cross-method fallback** — a Stored provider whose
     `api_key_env` names a set decoy variable: no store → `StoreUnavailable`;
     store installed, credential absent → `CredentialAbsent`; a send refuses
     as absent and transmits nothing. The decoy is never returned.
   - (c) **Still-referenced deletion** — two providers sharing one
     credential id: `delete_stored_credential` refuses with
     `StillReferenced { by: ["P Two"] }` and the key still resolves; after
     removing P Two the same deletion lands and the key reads absent.
   - (d) Consent withheld stores nothing — asserted in row 3.
   - (e) **Removed selected provider blocks** — removing the selected
     "Gone" records its block (`selection_blocked`); resolution returns the
     blocked stand-in naming Gone (no endpoint) instead of substituting
     "Keeper", and a send refuses `SelectedProviderRejected` with zero
     stub traffic. Selecting Keeper afterwards unblocks sends (the lift is
     name-scoped: Gone's block record stands and still refuses if Gone is
     named as a selection again — the engine's documented semantics, pinned
     here at host level for the first time).

## Dependency audit for A7 (grep + read, this stage)

- **`ai_engine` (incl. gevcard)**: references only itself (`super::`), std,
  and external crates. Zero references to `crate::app`, ratatui, crossterm,
  `crate::theme`, `crate::state`, or `crate::manage`. **Clean — no
  obstruction.**
- **`manage`**: depends only on `ai_engine::{client, persist, spanwrite,
  gevcard}` and `crate::state`. No editor dependency. **Clean.**
- **`state`**: the AI slice (`AiSlice`, `AddedProvider`, `BlockedSelection`,
  `StateOp`, the transact machinery) is engine-shaped and is what this proof
  drove. The module as a whole also carries viewer preferences (theme
  preset / compact / comments) and imports `crate::theme::PresetId`;
  `theme` itself sits on the viewer side (ratatui, highlight, find). Its
  one `crate::manage` reference is a doc comment. Classification:
  **A7 decision item, not a blocker** — the extraction either relocates
  `PresetId` / splits the state module, or leaves `state` host-side and
  extracts the AI slice with it as a dependency. Bounded, known, and the
  proof needed nothing from the viewer half.
- **`gev::ai` facade**: `ai_path()` delegates to
  `crate::theme::config_file_path`, but `ai_engine::paths` provides the
  same resolution engine-side (the theme wrappers delegate to it), and
  every management operation takes explicit paths anyway — this proof
  never resolved a default location. **Cosmetic.**
- **Host assembly is host code, by design**: merging fallbacks, threading
  selection blocks into `AiProviders::selection_blocks`, and mapping
  `AddedProvider → Provider` are three small steps every host performs
  (the panel performs them too). They are data assembly over public
  fields, not missing engine surface. Noted for A7's crate API design;
  not an obstruction.

## Counts (Linux, first-hand, decomposed)

- Root: **259/259** (lib 195, bin 0, cli 46, extraction_comments 9,
  extraction_stats 3, remaining targets 4+2) — unchanged.
- Tui `cargo test --all-targets`: lib **775/775** (unchanged), bin **7/7**,
  integration **34/34** (was 29: ai_client 6, **ai_host_proof 5 (new)**,
  ai_real_provider 2, ai_session 5, ai_stored 3, golden 2, highlight 9,
  state_cli 2). Tui total **816** (was 808; +5, all in the new target).
- Expected Windows: lib **772**, bin 7, integration **34**, tui total
  **813** (the +5 are platform-neutral by construction: controlled-
  descriptor fixture applied to the empty home before any write, loopback
  stubs with proxy scrubbing, no platform byte expectations, panic-safe
  env guard).
- Goldens: untouched (no production file changed). AI PTY smoke: not
  re-run — production code is byte-identical to `3938ed3`, whose release
  binary passed 67/67 in follow-up 5; the panel is untouched by this stage.

## Readiness for A7 — verdict

**Ready.** The A6 systems (provider management, configuration,
credential storage, authentication) operate fully independently of the
editor: a second host performed CRUD, selection, credential setup and
retrieval, discovery, authenticated requests, restart persistence, and
every security enforcement case through the public engine surface alone,
with zero production changes required. The only extraction-boundary item
is the known `state`/`PresetId` coupling, a bounded decision for A7 to
make deliberately — it obstructs nothing this proof needed. A7 itself
(crate extraction) has NOT been begun, per Jojo's instruction.
