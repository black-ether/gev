# A7B-RECOVERY — the state split inside gev

Checkpoint A7b of the A7 extraction (plan `~/workspace/rrg-a7-plan.md`
§8, as approved with R1–R4). Baseline `34bbd1f` (A7a, accepted; all
Windows tests passed). A7c NOT begun — this checkpoint stops for
Jojo's review + Windows verification.

Commits: `e217537` (preset string seam) · `265228f` (the split) ·
`429bad1` (new pins) · this document.

## Decisions recorded at this checkpoint (Jojo, 2026-12-07)

1. **The A7a CI gev-leg patch is PARKED until A7d.** The prepared
   workflow change (`~/workspace/rrg-a7a-ci-step.patch`, preserved
   with the A7a recovery record) does not land piecemeal; at A7d the
   complete three-package workflow (R3's form: CI independently
   builds and tests rrg, gev and gev-ai and checks the resolved AI
   dependency closure) lands together. No workflow change was
   attempted in A7b, and none should be in A7c.
2. **Correction binding A7d's dependency-boundary check:** the check
   must **fail if `cargo tree` itself fails**. No trailing `|| true`
   or equivalent masking of dependency-inspection errors — a broken
   inspection is a failed check, never a pass. (Also recorded in the
   plan's approval-record addendum.)

## The split's shape

One file (`state.toml`, all seven keys, format untouched), two
logical owners, one shared machinery:

- **`tui/src/state.rs` — the viewer owner.** Owns `preset`,
  `compact`, `comments`. `PersistedState` (the whole-file read
  shape), the tolerant combined `parse`, `load`/`load_from_path`/
  `path`, and a `StateOp` naming **only** the three viewer keys.
  Its `transact_state` accepts viewer ops only.
- **`tui/src/aistate.rs` — the AI owner (new).** Owns `ai_provider`,
  `ai_models`, `ai_providers`, `ai_blocked`: `AiSlice`,
  `AddedProvider`, `BlockedSelection`, the per-field tolerant AI
  parse (`parse_ai` / `parse_ai_value`), `load`/`load_from_path`
  for the slice, and an `AiStateOp` naming **only** the four AI
  keys. `transact_state` (fixed ops) and `transact_state_with`
  (computed ops) — the computed form hands the caller the fresh
  **`AiSlice`**, so manage's validation-inside-the-transaction now
  reads the slice it owns, never the whole state.
- **`tui/src/statefile.rs` — the shared machinery (new,
  crate-private).** The one transaction implementation both owners
  write through, moved once from the old `state.rs`: the lock and
  `persist::transact_bytes` core, fresh-read-inside-the-lock,
  delta application (via the `OpApply` seam each owner's op type
  implements), the single canonical render, malformed-content
  backup-and-proceed (D-A6c-1), unknown-field preservation
  (top-level scalars/tables and the `[[ai_providers]]` entries'
  nested cargo), and the shared `StateCommit` / `StateError` /
  `StateTxError` types (re-exported by both owner modules).
  **No second transaction implementation was forked** (Jojo's R1
  requirement); ownership disjointness is enforced by the op
  types — a viewer transaction cannot name an AI key and vice
  versa.

Design note, stated plainly: the parse/render core stays combined
inside `statefile` at this checkpoint — that is what "reuse the
same machinery, do not fork it" requires while both owners live in
one crate, and it is why **no render bytes change anywhere in
A7b** (see the re-base list). The per-owner parse/render
separation is the physical move A7d makes when `aistate` leaves
the crate; plan §3.4's render-order re-basing belongs to that
checkpoint, not this one.

**The preset seam (commit `e217537`).** `PresetId` is gone from
the state layer entirely: `PersistedState.preset` and
`StateOp::SetPreset` carry the plain name string the file always
stored; the state layer carries an unknown name verbatim, and
conversion to/from the theme's preset type happens at the app
boundary (`attach_state`, `note_state_commit`, `state_ops` in
`app/prefs.rs`, all via `PresetId::from_name` / `.name()`). The
state layer's file path resolves through `ai_engine::paths`, so
`state.rs`, `aistate.rs` and `statefile.rs` name no theme item at
all — pinned by `a7b_state_layer_names_no_theme_item` (below).
File bytes for every known name are unchanged (the string was
always what was stored; the writer now escapes the carried string
with the same basic-string escaper the AI fields use).

**Consumers.** `manage` writes through `aistate::transact_state_with`
and reads the slice through `aistate::load_from_path` in production
code (its tests keep whole-file reads on `state::load_from_path`);
the panel's `flush_state` splits its preference diff per owner —
strict and AI-preference transactions through `aistate`, viewer
preference through `state`, one shared preference posture in the
new `note_pref_result` — and each commit still reports the whole
file's fresh contents, so `note_state_commit` is unchanged in
what it adopts. `ai_panel`'s fresh-slice read and the app tests
name `aistate` paths. Authentication and provider-selection
behaviour are untouched: no ai_engine, resolution, block or
fallback logic changed.

## The cross-process bar (R1), re-run against the separated owners

`state::tests::a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_unknowns`
— the A7a R1 baseline pin, re-run at A7b with its children driving
the two **actual separated owner APIs**, not the original
single-module path: the viewer child writes only through
`state::transact_state` (viewer ops `SetCompact`/`SetComments`),
the AI child only through `aistate::transact_state` (AI ops
`SetAiProvider`/`SetAiModel`), 10 transactions each, concurrently,
over a file also carrying an unknown top-level scalar, an unknown
top-level table, and an unknown field nested inside an
`[[ai_providers]]` entry. **Result: pass** — both owners' final
values land (`compact = true`, `comments = true`,
`ai_provider = "prov10"`, model override `m10`) and every unknown
survives semantically. The same-slice companion pin
(`two_processes_disjoint_ai_slice_updates_both_survive`) moved to
`aistate::tests` and passes there against the AI owner alone.

## Re-based pins — the complete list

**Render-order re-bases: NONE.** No pin's expected bytes changed:
the shared canonical render is byte-identical to the pre-split
writer, so the A7a byte pins (`a7a_fully_stated_state_file_render_bytes`,
`a7a_ai_only_state_file_render_bytes`) stand exactly as pinned —
the fully-stated pin is now driven as two owner transactions
(viewer, then AI) and produces the same bytes; the AI-only pin
moved to `aistate::tests` unchanged in its assertion.

**Layer re-base (one, named):**
`parse_ignores_an_unknown_preset_name_but_keeps_compact` →
`parse_carries_an_unknown_preset_name_but_keeps_compact`.
The assertion's layer moved, by the checkpoint's design: the
state layer now carries an unknown preset name verbatim
(`Some("Nope")`), and the ignoring happens at the app boundary
where the string converts to the theme's preset type. File
semantics are unchanged — an unknown name is never applied —
and the seam is pinned end-to-end by the new
`a7b_preset_string_round_trips_verbatim_through_a_transaction`.

**Moved tests (subject split, assertions unchanged):**
state 27 → 24, aistate 0 → 3:
`a6f3_blocked_records_parse_render_and_round_trip`,
`two_processes_disjoint_ai_slice_updates_both_survive`,
`a7a_ai_only_state_file_render_bytes` — all now in
`aistate::tests`, driving the AI owner's own parse/transact/load
surface (the blocked pin's parse half now reads through
`aistate::parse_ai`).

**New pins (3, each genuinely new):**
- `aistate::tests::a7b_ai_owner_writes_preserve_the_viewer_triple_and_unknowns`
  — cross-preservation in the AI → viewer direction at the owner
  API level (viewer triple byte-canonical at the head of the
  file; unknown scalar + table survive an AI-owner write).
- `state::tests::a7b_preset_string_round_trips_verbatim_through_a_transaction`
  — the string seam end to end (see above).
- `ai_a7a::a7b_state_layer_names_no_theme_item` (integration) —
  `state.rs`, `aistate.rs`, `statefile.rs` name no `PresetId` /
  theme path; closes the exception the A7a boundary check
  recorded, whose scope comment now points here.

## Counts (Linux, decomposed; totals conserved + named pins only)

| Suite | A7a | A7b | Δ |
|---|---:|---:|---|
| root (rrg) | 259 | **259** | — |
| tui lib — `state::tests` | 27 | **25** | −3 moved, +1 new pin, +1 re-based in place |
| tui lib — `aistate::tests` | 0 | **4** | +3 moved, +1 new pin |
| tui lib — everything else | 751 | **751** | — |
| tui lib total | 778 | **780** | +2 new pins |
| tui bin | 7 | **7** | — |
| integration (9 files) | 38 | **39** | +1 (`ai_a7a` 4 → 5) |
| **tui total** | 823 | **826** | +3 named pins |

**Expected Windows:** lib **777** (Linux 780 minus the same 3
platform-gated tests as at A7a), bin 7, integration **39**,
tui total **823**; root 259. The three new pins are
platform-neutral (temp-dir transactions; a source-text read via
`CARGO_MANIFEST_DIR`).

Goldens untouched. `cargo check --all-targets` warning set
verified **identical** to the `34bbd1f` baseline (compared
warning-by-warning against a pristine checkout).

**AI PTY smoke: 67/67**, run against this tree's release binary
(scratch + log in `~/workspace/a7b-smoke/`; the canonical harness
driven with its binary path pointed at the A7b build). This
checkpoint touches state paths, so the smoke was required and
re-run, not cited.

**Footprint (R4 discipline, same methods as plan §7):** gev
release binary **53,507,552 B** vs the `56e7aa9` baseline
53,498,080 B — **+9,472 B (+0.018%)**, measured on the release
build from this tree. This is module-split codegen/linkage
noise, reported as measured; no dependency changed (versions
and features untouched), and no dependency-count claim is made
from it. rrg not rebuilt (its graph is untouched).

## What did not change

`ai.toml`, `state.toml` and gevcard formats and bytes; the seven
state keys and their values; corruption recovery and backup
behaviour; unknown-field preservation in both directions;
selection, blocks, model picks and fallbacks; every
authentication behaviour from A6g. No configuration migration,
no UI change, no workflow change (see decision 1), no new
dependency. A7c not begun.

## Addendum (2026-12-08): Windows verification — host-proof flake

Jojo's Windows run at `da0df50` left A7b verification incomplete:
the full `ai_host_proof` target failed intermittently (4 passed,
1 failed) while the isolated lifecycle test passed. The root
cause was convicted in the proof's own HTTP stub fixture — not
production code — and a narrow test-only correction is staged.
The full failure history, evidence and correction are recorded in
**A7B-WINDOWS-FAILURE-RECORD.md**. A7b verification closes only
on Jojo's Windows re-run of the full target at the corrected tip;
A7c remains unbegun until then.
