# A7F — completed record (A7f.1 fold correction + A7f.2 reload-and-reconcile)

Baseline: `windows-w5-verify` @ `2fc1d45` (A7e @ `cafa57d` + the
CI workflow commit). The line landed as two independently
committed corrections on `wip/a7f-checkpoint`, staged together on
`windows-w5-verify`:

- `e453755` — **A7f.1**, the fold correction (Jojo's Option 1,
  approved for both folds).
- `2b414cd` — **A7f.2**, the originally approved
  reload-and-reconcile at panel open, re-based on the corrected
  fold.

Approval condition (Jojo): A7f was approved as a separate
checkpoint before final A7 acceptance, *subject to A7e Windows
verification* — Jojo's Windows run at this tip covers the
combined A7e+A7f line, the established pattern. **A8 not begun.**

## 1. History: the S4 halt (preserved)

A7f was first dispatched on the brief's claim that no
outstanding `SetAiProviders` diff can occur at panel open. The
S4 verification found the claim **FALSE** and the checkpoint
halted with no production code changed (record committed as
`d0434d4`; the full halt record, including the two probe sources
verbatim, is preserved in that revision of this file).

The mechanism the brief missed is the **commit fold**:
`state_ops()` derives outstanding ops by diffing working vs
known, and `note_ai_commit` folded every committed transaction
**wholesale** into `state_ai_known` (`commit.state` being the
fresh file contents with the ops applied). When this process
landed any AI write while another process had changed an
untouched field, `known` adopted the other process's value while
`working` kept the older one, and the next derivation reported
an op on a field this process never changed — a **fold
artefact, not user intent** — which could stand outstanding at
panel open. Two probes (run on the baseline, reverted, sources
in `d0434d4`) proved real harm with no panel open, on the
ordinary persist/exit-flush path: (1) a foreign-added fallback
provider Y deleted by a derived `SetAiProviders([X])`; (2) a
foreign pick reverted by a derived `SetAiProvider` after an
unrelated model write. A third probe (recorded in
`~/workspace/rrg-a7f-viewer-fold-probe.md`) proved the same
artefact on the **viewer fold**: a foreign `compact = true`
adopted into known by an unrelated theme-cycle commit, then
reverted by a derived `SetCompact(false)` at exit flush.

Jojo's decision (2026-12-08): **Option 1 for both folds** —
narrow the fold to per-op adoption — run as A7f.1, gated, then
resume the approved reconcile as A7f.2. No explicit op queue, no
three-way live merge, no new dependencies or architecture.

## 2. A7f.1 — the fold correction (`e453755`)

`note_ai_commit` and `note_state_commit` (`tui/src/app/prefs.rs`)
now receive the committed transaction's op list (threaded from
`flush_state`, the only caller) and adopt **only the fields the
ops named, at their actual granularity**:

| Op | Known adopts |
|---|---|
| `SetAiProvider(p)` | the pick only |
| `SetAiModel { provider, .. }` | that provider's entry in the model map only |
| `RemoveAiModel { provider }` | that entry's removal only |
| `SetAiProviders(..)` | the fallback list only |
| `SetAiBlocked(..)` | the block list only |
| `SetPreset` / `SetCompact` / `SetComments` | that viewer field only |

Untouched fields keep their previous known values; the wholesale
fold is gone, so a foreign change to an untouched field can
never enter `known` behind the working value's back, and no
derived op can be manufactured from it.

**Definition (docs updated in code):** `known` is a **per-field
reconciliation basis**, not a complete disk snapshot — each
field's known value is the value this process last reconciled
for that field: at attach, at a reload, or by a committed op
naming exactly that field. Recorded on `state_ops`,
`note_state_commit` / `note_ai_commit`, the `Model` state fields,
and `StateCommit` in gev-ai's `statefile` (which now warns
callers against wholesale adoption).

Preserved exactly: op coalescing (the diff still recomputes
from the known/intended pair), the bounded retry mechanism
(`MAX_PENDING_ATTEMPTS`, poll retry, stuck disclosure), and
exit-flush behaviour — the full pre-existing suites pass
unchanged. First-write and partially populated behaviour are
pinned by new tests (below): an unpinned basis still diffs as
"every field", so the historical complete-the-triple first
write falls out as before, and the fold then pins exactly the
fields that write landed.

**Permanent regression tests** (gev lib, all in
`tui/src/app/tests.rs`):

- `a7f1_foreign_fallback_provider_survives_an_unrelated_pick_and_exit_flush`
  — AI probe 1, landed: B's added fallback Y survives A's pick
  and exit flush; known's providers list is NOT adopted
  wholesale (the probe's intermediate assertion inverted, as the
  fix requires).
- `a7f1_foreign_pick_survives_an_unrelated_model_override`
  — AI probe 2, landed, with the granularity pin: A's model
  commit acknowledges only X's entry (known's pick stays A's
  landed X, never B's Y; B's own model entry for another
  provider is not adopted into the known map); B's pick and B's
  model entry both survive the exit flush.
- `a7f1_foreign_compact_survives_an_unrelated_theme_cycle`
  — the viewer probe, landed: **the viewer fold DID exhibit
  the artefact** (evidence: §1 and the probe record); under the
  fix the theme-cycle commit acknowledges only the preset, known
  compact keeps A's basis value, and B's `compact = true`
  survives the exit flush.
- `a7f1_genuine_unlanded_intent_survives_an_intervening_foreign_commit`
  — intent authored in memory, a foreign commit lands in
  between, the intent still flushes correctly (pick + model
  land through the fresh transaction) and clobbers nothing of
  B's, including across a further unrelated commit.
- `a7f1_first_write_from_no_state_file` — no file at attach:
  first viewer write completes and pins the whole triple; first
  AI write pins only its own field; nothing stays outstanding.
- `a7f1_partially_populated_state_file` — one viewer key + only
  the AI pick stated: the triple stays unpinned until the next
  viewer change completes it; a later pick change acknowledges
  only the pick, and a model override B added on disk is
  neither adopted nor clobbered.

**A7f.1 gate (green before A7f.2 began):** gev lib 509/509
(503 + 6), all other counts at baseline; grand total 1091.

## 3. A7f.2 — reload-and-reconcile at panel open (`2b414cd`)

`open_ai_panel` now calls `ai_reconcile_state_at_open` before
`ai_reresolve` (`tui/src/app/ai_panel.rs`):

1. **Outstanding ops** are computed from the current
   (known, working) pair via `state_ops()` (visibility widened
   to `pub(super)` for this call; no other change).
2. **Checked fresh read** of the slice from the attached state
   path (`read_ai_slice_checked`, §4).
3. **Adoption:** the fresh slice becomes both known and
   working. Definitions and blocks arrive exactly as the other
   process left them — the panel never authors either, so
   adoption can restore nothing and overwrite nothing (S1).
4. **Re-application:** the outstanding preference ops are
   re-applied onto the adopted working slice — local intent
   wins same-field conflicts — filtered (below), so the diff
   machinery re-derives exactly that intent against the new
   known slice and the ordinary bounded retry / exit flush
   lands it (S5). Resolution then proceeds through the single
   `merged_with_state(&state_ai)` call in `ai_reresolve`, on
   the reconciled slice.

**S4 re-verified in its new form:** outstanding ops at panel
open are now genuinely authored intent only. The fold-artefact
source is removed by A7f.1 (a commit advances `known` only for
fields its own ops named, so no diff can be manufactured from a
foreign change). No other source of non-intent ops exists: the
working slice's fields are mutated only by the pick and model
writes the diff reads, and by reloads, which adopt known and
working together. A derived `SetAiProviders` — which the panel
cannot author — is in any case never re-applied at reconcile
(step 4 handles only preference ops, and drops it explicitly).

**Safeguards, as implemented:**

- **S1** — removed definitions are never restored and fresh
  blocks never overwritten: both come only from the step-3
  adoption; the re-application touches only the pick and model
  fields, and a re-applied pick of a removed provider is safe
  by construction (the adopted block is untouched by preference
  ops, so resolution returns the blocked stand-in; the block
  lift remains manage's explicit-selection rule).
- **S2** — a model override is NOT re-applied when its provider
  is blocked in the fresh slice or defined nowhere fresh
  (neither a fresh fallback definition nor a file definition
  from the same `load_providers` the resolution uses).
- **S3** — fail closed (§4): the failure is announced in the
  transcript, recorded on the panel (`AiPanel::state_unreliable`),
  and `ai_apply_provider` installs only the blocked stand-in
  while it stands — whatever the pick does — and the
  provider-driven credential prompt stays shut. A successful
  reconcile or state reload clears it (not sticky).
- **S5** — pending intent and the bounded retry mechanism are
  untouched: re-applied intent is ordinary working-slice state,
  landed by the existing poll retry and exit flush.

**Tests** (gev lib, `tui/src/app/tests.rs`; the B-side changes
are simulated by rewriting the state file / ai.toml between
attach and open, the established harness pattern):

- `a7f2_reopen_adopts_a_state_defined_providers_removal_and_block`
  — W1 shape (a): no resurrection in the list or on disk,
  blocked stand-in at open.
- `a7f2_reopen_adopts_the_block_on_a_promoted_twin`
  — W1 shape (b): the state twin stands in the list but
  resolves blocked under the adopted block.
- `a7f2_reopen_preserves_unlanded_intent_and_adopts_foreign_changes`
  — unlanded pick + override win their fields, B's fallback
  provider is adopted, resolution consumes the reconciled
  slice, and the landing clobbers nothing of B's.
- `a7f2_reopen_filters_intent_against_fresh_removals_and_blocks`
  — S1/S2: definition not restored, override not recreated,
  block adopted; the surviving pick resolves blocked; the exit
  flush writes back only the pick.
- `a7f2_reopen_fails_closed_when_the_state_file_cannot_be_read_reliably`
  — S3: announced, stand-in only, clears on repair + re-open.
- `a7f2_reopen_treats_an_absent_state_file_as_empty_not_unreliable`
  — absence is the empty slice, not a failure.
- `a7f2_reopen_with_no_disk_change_is_a_no_op`
  — held slice unchanged, known == working, the open writes
  nothing.

## 4. S3's "reliably", defined

The ordinary slice loads are infallible tolerant reads (any
failure yields the empty slice), which cannot distinguish "no
state" from "state unreadable". The reconcile's checked read
defines **reliably** against that taxonomy: the file is
**absent** (the empty slice is the truth), or it **reads as
UTF-8 and parses as a TOML document** — per-field tolerance
inside a parseable document is the established discipline, the
same one the transaction machinery's parse applies. An I/O
failure, invalid UTF-8, or a document that does not parse at
all is unreliable: its security-relevant contents (definitions,
blocks) cannot be known, so the open fails closed instead of
resolving from the stale slice.

## 5. W2 — unresolved pre-release security requirement (standing)

Per Jojo's classification, recorded here as required:

**W2 (an already-open panel's installed session config predates
another process's provider removal and block) remains UNRESOLVED
and is a pre-release security requirement.** It is inherent to
the A5 resolve-once snapshot design: a panel that is already
open when process B removes the selected provider and records
the block keeps sending under the config it resolved at open (or
at its last re-resolution) until it re-resolves. A7f closes W1
(the re-open window) only; W2 would need a send-time freshness
rule, which no approved checkpoint currently scopes. It must be
resolved — or explicitly accepted as a documented residual risk
by Jojo — before release. A pointer to this record stands in
the A7 plan's approval record (`~/workspace/rrg-a7-plan.md`).

## 6. Counts, footprint, smoke

Linux, decomposed (baseline @ `2fc1d45` → this tip):

| Package | Lib | Bin | Integration | Total |
|---|---|---|---|---|
| rrg (root) | 195 + 46 + 9 + 3 + 4 + 2 = 259 | — | — | 259 (unchanged) |
| gev | 503 → **516** (+6 A7f.1, +7 A7f.2) | 7 | 18 | 528 → **541** |
| gev-ai | 277 | — | 21 | 298 (unchanged) |
| **Grand total** | | | | 1085 → **1098** (+13, all named above) |

Expected Windows grand total: **1082 + 13 = 1095** (the −3
platform delta sits in gev-ai's lib, untouched by this line; all
13 new tests are platform-neutral panel/state tests in gev's
lib).

Every A6h security case, A6d pin and A6f-3 block pin passes
unchanged (gev-ai integration 21/21 incl. the host proof;
gev lib's block/selection pins green). Goldens untouched (no
golden file in the diff). `cargo check --all-targets` clean in
gev and gev-ai with the baseline warning sets (gev lib 1, gev
lib-test 2, gev-ai lib 1 — identical to the pre-line sets).

**PTY smoke: 67/67** against this tree's release binary
(scratch/log in `~/workspace/a7f-smoke/`).

**Footprint (measured):** gev release **53,647,928 B** vs
53,638,392 B at the `2fc1d45` baseline = **+9,536 B** (the
reconcile + checked read + per-op folds, reported as measured);
rrg release **44,583,168 B**, identical. gev-ai closure
unchanged (no dependency changed anywhere in this line).
