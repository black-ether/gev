# A7E-RECOVERY — provider-resolution assembly consolidation

Baseline: `3368b01` (A7d, accepted; Windows verification fully
green). A7e is the mandatory final A7 checkpoint (R2): the
load → merge-fallbacks → thread-blocks → resolve assembly every
host hand-wrote is now one shared operation in gev-ai, and every
host is migrated onto it. Commits: `6c91017` (the shared assembly
in gev-ai; manage's test assembly and the host proof migrated),
`3ddd781` (panel + panel tests migrated; A7a pins converted),
plus this document. A8 not begun.

---

## 1. State-freshness finding (assessed FIRST, before the consolidation)

**Question (Jojo, from the A7d nuance):** a host holding a stale
`AiSlice` snapshot while another process removes a provider and
records a selection block — can the stale snapshot undermine
provider-removal security?

**Verdict: YES for the state slice, in one concrete window; the
file side is already fresh. The fix is broader than A7e's scope,
so per Jojo's instruction it is reported here, not introduced;
the consolidation below does not depend on it and was completed
in full. Nothing in this checkpoint changes snapshot timing.**

### Where snapshots are taken and how long they live

- **The panel's `state_ai` slice is loaded once per process** —
  at state attach (`tui/src/app/prefs.rs`, `load_state`: the
  panel's choices "start from it") — and afterwards is refreshed
  only by the panel's *own* writes: its transactions fold back
  (`note_ai_commit`), its pending-select retry landing
  (`poll_pending_select`), and `ai_reload_state()`, which is
  called **only after management operations the panel itself
  drove** (the four post-operation sites in `ai_panel.rs`) and
  the pending-select landing. It is **not** re-read at panel
  open, and **not** re-read at send time.
- **`ai.toml` IS re-read at every panel open**
  (`open_ai_panel` → `ai_reresolve` → `ai::load_providers` —
  "a fresh load on every open: an ai.toml edit takes effect").
  So the file home of a removal is always honoured at the next
  open; the state home (fallback definitions + `[[ai_blocked]]`
  records) is the stale side.
- **The session config is a snapshot by design** (the A5
  decision: the session owns its resolved config). `Session::send`
  refuses on the `selection_block` carried in the config it was
  handed; nothing re-resolves at send time, in any host.
- **Management operations never act on stale state**: every
  `manage` operation transacts through `transact_state_with`,
  whose closure receives the slice fresh-read under the lock.
  A short-lived host that loads its slice at assembly time (the
  A6h host proof: `effective_set`/`host_cfg` re-load per call)
  has no window at all.

### The two windows

- **W1 — the re-open window (the security-relevant one).**
  Editor process A is running. Process B (a second gev
  instance, or a future CLI) runs `manage::remove_provider`
  for the selected provider P: the definition is deleted and a
  block is recorded in `state.toml`. A closes and re-opens the
  panel: `ai_reresolve` loads `ai.toml` fresh but merges
  fallbacks and — before A7e, threaded blocks; after A7e, builds
  — from A's **process-start slice**. Consequences:
  - If P was **state-defined**: P's definition is resurrected
    from A's stale slice into the merged list, the block B
    recorded is absent from that slice, and resolution returns
    P's real config. A can send to a provider another process
    removed. **Fully undermined.**
  - If P was **file-defined with a state twin**: the file
    definition is correctly gone (fresh load), the twin enters
    from the stale slice, the block is missing → resolution
    returns the **twin's** config. This is precisely the
    promoted-twin scenario the A6f-3 block exists to stop.
- **W2 — the already-open panel.** The panel is open with a
  resolved config installed in the session; B removes P; A's
  next send uses the pre-removal config. This window is
  inherent to the A5 snapshot design (any resolve-once host has
  it; for a per-invocation CLI it is milliseconds wide, for a
  long-lived editor session it is the session's lifetime). It
  is recorded for completeness; it is not specific to the
  state slice and no assembly change can close it — only a
  send-time freshness rule could.

### Why the fix is out of A7e's scope, and what it would take

Closing W1 means the panel re-reads the AI slice at panel open
(or at re-resolve). That is a change to the panel's *state
machinery*, not to the assembly: `state_ai` is also the
preference-diff baseline (`state_ai_known`), and a reload that
adopts the fresh slice wholesale would silently discard
unlanded in-memory preference intent (e.g. a model pick whose
write failed and stands as an outstanding diff) — the reload
must be reconciled with the diff machinery, which is prefs
behaviour, with its own pins. That deserves its own gated step
(Jojo's call: an A7f, or folded into A8's host work), designed
against the diff rules, not folded into a consolidation whose
bar is "no semantics change".

What A7e *does* do for this: after the consolidation, the
panel's snapshot consumption is exactly one call
(`merged_with_state(&self.state_ai)`) at exactly one site, and
every future host's is likewise one call — a freshness rule
("reload the slice before building") is a one-site change per
host from here, instead of a recipe step scattered across five
hand-written copies.

---

## 2. The new API shape (gev-ai, `client`)

- **`AiProviders::merged_with_state(&self, slice: &AiSlice)
  -> AiProviders`** — the snapshot-in merged-set builder
  (approved shape): merges the snapshot's fallback definitions
  (file wins name clashes, the A6b rule) and threads the
  snapshot's blocked records in as the set's
  `selection_blocks`. Blocks are part of the input type, not a
  step a caller can forget.
- **`AiProviders::resolve_for_use(&self, slice: &AiSlice)
  -> AiConfig`** — the thin form: build, then `resolve` with
  the snapshot's pick and the snapshot's remembered override
  for that pick. This canonises the established host shape
  (A6h) exactly; the panel's differing call (builder +
  `resolve(pick, None)`, override applied at its own second
  step in `ai_apply_provider`) is named in the method's docs
  as the deliberate exception it has always been — nothing was
  unified silently, and `resolve()` itself is unchanged.
- **The two hand mappings are now conversions on the state
  types** (`ai/src/aistate.rs`): `From<&AddedProvider> for
  Provider` and `From<&BlockedSelection> for SelectionBlock`.
  manage's private duplicate of the first now delegates to it.

## 3. Lower-level surface review (Jojo requirement 1)

Every exposed operation a future host could assemble a send
path from was reviewed for "can removal blocks be accidentally
omitted through it":

- **`merged_with_fallbacks` — now `pub(crate)`.** It threads
  no blocks and was the first half of every hand-written copy.
  After the migrations, its only callers are inside gev-ai
  (the builder itself, and manage's list-only `effective_list`,
  which never resolves for send). A host outside the crate can
  no longer assemble a merged set by hand at all: the only way
  in is `merged_with_state`, where block threading is
  non-optional.
- **`selection_blocks` field — stays `pub`, role changed.**
  It must stay public: `AiProviders` is constructed by struct
  literal outside `client` (manage's removal-aftermath
  assembly uses `..AiProviders::default()`), and the field is
  how tests and hosts *inspect* a set's blocks. After this
  checkpoint no host assigns it as an assembly step (grep:
  the only remaining assignments are `client`'s own
  constructors and its in-module tests, plus the builder).
  Its doc now says so. Residual path, recorded honestly: a
  host could still hand-construct an `AiProviders` literal —
  but that requires hand-writing the merge and the dedup too,
  i.e. it is no longer the easy path, and the natural API
  (load + builder) is shorter than the dangerous one.
- **`resolve` — unchanged, docs now point at the snapshot
  path.** Resolving a bare parse remains the documented
  config-only behaviour (`AiConfig::from_toml_str`); it is not
  a substitute for the state-aware path, and its doc says so.
- **`config_for` / `blocked_config` — unchanged.** The panel's
  held-list pattern (re-applying the armed block, applying the
  displayed provider's override) is legitimate host behaviour
  over a set the builder produced; the block-lift rule stays
  panel-side in `ai_apply_provider`, as approved.
- **`load_from` — unchanged.** Loading is not the dangerous
  step; every migrated host still loads through it (or gev's
  `load_providers` over it).

## 4. Migrations, one host at a time

1. **manage's test assembly** (`ai/src/manage.rs`,
   `send_path_cfg`): hand merge + hand block threading →
   `merged_with_state(&state.ai).resolve(pick, None)` — the
   pick stays the argument (the selection under test), the
   override stays `None` (the panel shape it mirrors). All
   A6f-3 block pins that resolve through it pass unchanged.
2. **The A6h host proof** (`ai/tests/ai_host_proof.rs`):
   `effective_set_with_slice` → `merged_with_state`;
   `host_cfg` → `resolve_for_use`; its private
   `provider_from_added` copy deleted. Every A6h security
   case passes unchanged (5/5), including the
   removed-selection block case, which now resolves
   the removed name through the shared operation.
3. **The panel** (`tui/src/app/ai_panel.rs`, `ai_reresolve`):
   the hand-mapped fallbacks, merge and block threading →
   `parsed.merged_with_state(&self.state_ai)`; the rest of
   `ai_reresolve` (merged-set bookkeeping: list,
   `system_prompt_extra`, `context_policy`, `log_dir`,
   `preferred`, `auth_errors`) is untouched — the builder
   returns the set precisely because this host consumes more
   than the config.
4. **The panel tests' engine twin** (`tui/src/app/tests.rs`,
   `a6a_engine_config`): hand-built list + struct-literal set
   → `merged_with_state(state)`, keeping its two-phase
   resolve (pick, then the picked provider's override). One
   recorded behaviour note: the twin's hand copy threaded NO
   blocks (it cloned the parsed set's always-empty field);
   the shared assembly threads them, so the twin now matches
   the panel in the blocked cells by construction. The A6a
   group-2 equivalence pins pass unchanged (503/503).

## 5. A7a test conversions (Jojo requirement 3)

`tui/tests/ai_a7a.rs`: the three assembly-agreement
characterisations are converted to direct regression tests
against the shared operation — each states its input and
asserts the expected outcome (provider, endpoint, model,
auth, credential, block stand-in) itself:

- `a7a_assembly_copies_agree_on_plain_and_fallback_selections`
  → **`a7e_snapshot_assembly_resolves_the_selector_and_a_fallback_pick`**
  (selector resolution with Alpha's exact fields; fallback
  pick with the merged list's order [Alpha, Beta, Gamma] and
  Gamma's exact stored-auth fields).
- `a7a_assembly_copies_agree_on_a_blocked_selection`
  → **`a7e_snapshot_assembly_blocks_a_removed_selection`**
  (the merged set honestly lists the file's Beta, not the
  twin; the resolution is the stand-in with the block's name
  and reason and nothing sendable).
- `a7a_assembly_model_override_is_the_only_input_difference`
  → **`a7e_resolve_for_use_applies_the_remembered_override`**
  (resolve-for-use yields `alpha/override`; the panel shape
  yields `alpha/m1`; each asserted against its expected
  value directly).

The three hand-written shape helpers and the file's own
`provider_from_added` copy are deleted. The two boundary
tests in the same file are untouched. No test was added or
removed: the file still holds 5 tests, and no equivalence
test remains as the only coverage of any behaviour above.

## 6. Counts (Linux, decomposed; totals conserved)

| Package | Baseline `3368b01` | A7e | 
|---|---|---|
| root (rrg) | 259 | **259** |
| gev lib / bin / integration | 503 / 7 / 18 | **503 / 7 / 18** |
| gev-ai lib / integration | 277 / 21 | **277 / 21** |
| **Grand total** | **1085** | **1085** |

Expected Windows grand total: **1082** (the established −3
platform delta, unchanged — no test added, removed, or
re-homed; conversions changed bodies, not counts).
Goldens untouched (no golden file in the diff). `cargo check
--all-targets` clean in gev and gev-ai; warning sets are the
baselines' (gev lib: the pre-existing `unused variable: home`
in the panel tests; gev-ai lib: manage's pre-existing
`unused_mut`, both verified present at `3368b01`).

## 7. Measurements (plan §7 methods, reported as measured)

- gev-ai closure: `cargo tree --prefix none`, unique
  name+version = **134 including gev-ai itself → 133
  external — zero delta**; `--edges normal` = 129 external,
  matching A7c's figure. The corrected R3 forbidden-set grep
  over the resolved normal closure: **no hits**.
- Release footprints, fresh builds at this tip:
  gev **53,638,392 B** vs A7d's 53,645,720 B = **−7,328 B**
  (measured; linkage/codegen noise at this magnitude, not a
  claimed saving); rrg **44,583,168 B — identical**.
- AI PTY smoke: **67/67** against this tree's release gev
  (scratch + log in `~/workspace/a7e-smoke/`; the panel
  resolution path changed, so the run was required, not
  cited).

## 8. CI workflow status — STILL NOT LANDED (gates A7 acceptance)

The three-package workflow commit was applied and pushed
again during A7e as its own commit; GitHub **rejected the
push with the same reason** as at A7a/A7d: the VM's OAuth
token lacks the `workflow` scope ("refusing to allow an
OAuth App to create or update workflow
`.github/workflows/test.yml` without `workflow` scope").
The commit was removed from the staged history (the branch
tip contains no workflow change); the complete change is
preserved, current against this tip and verified to apply
cleanly, at `~/workspace/rrg-a7d-ci-workflow.patch`. The
boundary step in it was verified locally in both directions
at A7d (clean closure passes; a failing `cargo tree` exits
the step non-zero before any grep — `set -euo pipefail`, no
`|| true`). **A7 acceptance remains gated on this landing**
(Jojo: `gh auth refresh -s workflow`, or his own application
of the patch) — stated plainly, not claimed as done.

## 9. Preserved, explicitly

Every A6h security case (host proof, 5/5, semantics
unchanged); the A6d pins and A6f-3 block pins (gev-ai lib
277/277); all A6g authentication behaviour (no auth code
touched); configuration formats (no file format touched);
the dependency boundary (§7). The freshness finding in §1
is the one open item this checkpoint surfaces: it is
reported, scoped, and **not** fixed here, by Jojo's
instruction for exactly that case.
