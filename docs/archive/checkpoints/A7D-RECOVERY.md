# A7D Recovery Record — manage + aistate join gev-ai, the shim comes off

**Stage:** A7d of the A7 extraction (plan: `~/workspace/rrg-a7-plan.md`
§2/§3/§5/§6/§8, as approved with R1–R4 and Jojo's A7d instructions).
Baseline: `windows-w5-verify` @ `787b603` (A7c accepted; all Windows
tests passed). A7d moves the provider-management layer and the AI
state owner into gev-ai, removes the A7c re-export shim, relocates
the A6h host proof into gev-ai's tests, and resolves the deferred CI
workflow update. **A7e (resolution consolidation) and A8 were NOT
begun.** gev-ai remains strictly an internal library — no binary, no
CLI surface; the user-facing executable is gev.

Commits: `43022e8` (manage + aistate + statefile into gev-ai) ·
`6e95de5` (shim removal, call-site migration, host-proof relocation,
AppendGate restoration) · this document. The CI workflow commit was
prepared and attempted; it is **not in this history** — see "CI
workflow — prepared, push REJECTED" below.

## The move inventory

Into gev-ai (`ai/src/`):

- **`manage.rs`** (from gev crate level; 63 unit tests move with it).
  Path plumbing only: `crate::ai_engine::…` → `crate::…` (the engine
  is this crate now); its tests' whole-file state reads
  (`crate::state::load_from_path`, 38 sites) now read through a
  test-local `load_state` helper over `aistate::load_from_path` —
  every assertion reads the AI slice alone, which is all any of
  them ever asserted over (each call site's `.ai.…` field access is
  unchanged). Its header doc records why the old crate-level
  placement reason (the state file's AI slice was the host's) no
  longer holds.
- **`aistate.rs`** (from gev; 4 unit tests move with it). See the
  statefile section for its parse/render. Its `load()`/`path()` now
  resolve through this crate's `paths` (the same home chain the
  host's viewer owner uses). One test adaptation, named: the A7b
  cross-preservation pin (`a7b_ai_owner_writes_preserve_the_
  viewer_triple_and_unknowns`) read the viewer triple back through
  the host's `crate::state::load_from_path`; in this crate it reads
  the triple back as the preserved TOML values they are to this
  owner, and the AI fields through its own `load_from_path` — the
  host-side typed read-back of the pair is covered by the pins that
  stayed in gev (below). Assertions' substance is unchanged.
- **`statefile.rs`** — the shared machinery, generalized (below).

Out of gev: `tui/src/statefile.rs` deleted (its contents live in
gev-ai now); `tui/src/lib.rs` loses `pub mod manage`,
`pub mod aistate`, `pub(crate) mod statefile`, the `ai_engine`
shim, and the `ailog` re-export now names `gev_ai::ailog`
directly.

The **host proof** (`ai_host_proof.rs`, 5 tests) moved from
`tui/tests/` to `ai/tests/`: it names only `gev_ai` modules — the
host crate is not even nameable from its test target, so the
A6h boundary property is now enforced by the manifest, not by
import discipline. Import plumbing only; no assertion changed.

The **A7a pins** (`tui/tests/ai_a7a.rs`, 5) stayed in gev per
ownership (they assemble through the host's `gev::ai` facade) with
two updates: the source-boundary walk now covers the whole gev-ai
tree (manage and aistate are inside it), and the
`a7b_state_layer_names_no_theme_item` check follows the state
layer across both crates (`state.rs` in gev; `aistate.rs` +
`statefile.rs` in gev-ai).

## The statefile's resulting home and shape

`statefile` lives in gev-ai as **the one** state transaction
implementation, generalized over the owner's contents type:

- `gev_ai::statefile` provides `StateContents` (an owner's keys,
  its tolerant parse of them, its render), `OpApply<S>`, the
  generic `transact` / `transact_ops` over `persist::transact_bytes`,
  `StateCommit<S>` / `StateError` / `StateTxError<E>`, the
  unknown-key split (keys an owner does not own are preserved
  unknowns to it), backup-and-proceed corruption recovery, and the
  canonical scalar order of the file (`preset`, `compact`,
  `comments`, `ai_provider`).
- `gev_ai::aistate` implements it for `AiSlice` (its parse was
  already its own; its **render is its own now** — the per-owner
  parse/render separation plan §3.4 assigned to this move).
- gev's `state` implements it for a new `ViewerState` (the three
  viewer keys); its render places the preserved AI sections in
  their canonical positions. `PersistedState` remains gev's
  whole-file **load** shape, its parse composing both owners'
  reads over one document.
- One `state.toml`, one lock, one recovery rule, one transaction
  counter (the test-only `transact_count` lives in the shared
  machinery and counts both owners' transactions on a thread, as
  the app pins require; it compiles only under `test` /
  `test-support`, the gevcard seam pattern).
- The panel's commit folding split by owner (`prefs.rs`):
  `note_state_commit` folds a viewer commit into the known triple,
  `note_ai_commit` folds an AI commit into the known slice, both
  through one `commit_disclosure`. In a single process the two
  folds adopt exactly what the pre-split whole-file commit
  adopted; the one behavioural nuance is that a commit no longer
  opportunistically refreshes the *other* owner's known state
  under concurrent multi-process edits — each owner's known state
  is refreshed by its own commits and by loads.

**Render/parse consequences, stated plainly (plan §3.4):**

- **No byte pin was re-based.** Every pre-existing render pin —
  the A7a fully-stated and AI-only byte pins included — passes
  exactly as pinned: each owner's render reproduces the historical
  canonical layout for its own keys and places the other owner's
  scalar keys in their canonical positions.
- A rewrite by one owner re-renders the *other* owner's table
  sections from their preserved values in the serializer's
  formatting (key quoting/order inside `[ai_models]` /
  `[[ai_providers]]` / `[[ai_blocked]]` is the serializer's, not
  the typed writer's) — the long-standing unknown-preservation
  limitation, now applying across owners. Semantics are exact;
  the owning owner's next write restores typed formatting.
- Symmetrically, a field of the other owner's that is wrong-typed
  for its owner is now preserved verbatim by this owner's writes
  (it is an unknown to this owner) instead of being dropped by
  the formerly combined parser; the owning owner's own writes
  still apply its tolerant parse exactly as before.

**Cross-process bar (R1), post-move:** the separated-owner pin
`a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_
unknowns` stayed in gev's `state::tests` — by design: it drives
**both** owners, and gev is the crate that links both (its AI
child now calls `gev_ai::aistate::transact_state` in-process).
It passes against the post-move owners, unknowns included. The
same-slice companion pin moved with `aistate` into gev-ai and
passes there.

## Visibility restorations

- **`client::AppendGate` / `append_gate`: `pub` → `pub(crate)`.**
  The A7c widening existed only because manage composed the gate
  across the crate boundary; manage is in-crate again, and a
  tree-wide grep confirms no other consumer (gev names neither).
  The A6a-pinned behaviour is untouched; the doc notes on both
  items record the widening and the restoration.
- **The A7c test-path strings** (child-process `--exact` paths)
  stay as re-pointed — they name gev-ai test paths, which is
  where those tests live.
- **Session's test seam** (`install_request` / `seed_history`,
  `cfg(any(test, feature = "test-support"))`) stays as-is: the
  panel's disconnect pins in gev still stage through it across
  the boundary (verified in use at `app/tests.rs`).
- **One widening made, named:** `aistate::parse_ai_value`
  `pub(crate)` → `pub` — gev's whole-file load composes the AI
  owner's read over its parsed document; it is the owner's read
  surface, exported for exactly that composition.

## CI workflow — prepared, push REJECTED (action needed)

The complete three-package workflow was prepared as a single
commit over `.github/workflows/test.yml`: independent
`cargo test --all` steps for **rrg** (root), **gev** (`tui/`) and
**gev-ai** (`ai/`), plus an enforced boundary step that resolves
gev-ai's closure and greps it for the forbidden set. It
supersedes the parked A7a patch (`~/workspace/
rrg-a7a-ci-step.patch`), which it absorbs.

**It did not land.** The push was rejected by GitHub with the
same scope error as at A7a: *"refusing to allow an OAuth App to
create or update workflow `.github/workflows/test.yml` without
`workflow` scope"* — this VM's `gh` token still lacks the
`workflow` scope. Per the checkpoint's instructions the commit
was removed from the staged history and the complete change is
preserved as a patch: **`~/workspace/rrg-a7d-ci-workflow.patch`**
(apply with `git apply` from the repo root, or land it from any
client whose token carries the `workflow` scope). Nothing else
in A7d depends on it; the staged branches contain no workflow
change. **The boundary checks are therefore enforced locally
(below) but not yet in CI** — closing this needs Jojo's
`gh auth refresh -s workflow` or his own application of the
patch.

The check's form, verified locally in both directions:

- Structure: `set -euo pipefail` + command substitution, so a
  `cargo tree` failure fails the assignment and the step — no
  `|| true`, no masking (Jojo's A7b correction). Negative control
  run locally: a failing `cargo tree` exits the step non-zero
  (101) before any grep runs.
- Pattern: `^(rrg|gev|ratatui|crossterm|syntect) |^tree-sitter($|-| )`
  — one recorded deviation from the R3 pattern as written at
  A7a/A7c: the tree-sitter alternative gains a space branch,
  because `cargo tree` prints the bare crate as
  `tree-sitter v0.27.2`, which `($|-)` alone does not match.
  Demonstrated locally: the pattern hits 76 lines in gev's tree
  (which legitimately contains the forbidden set) and **zero**
  in gev-ai's.

## Counts — conserved, decomposed

Baseline at `787b603` (Linux, re-measured at this checkpoint's
start): root 259; gev lib 570, bin 7, integration 23 (ai_a7a 5,
ai_host_proof 5, golden 2, highlight 9, state_cli 2); gev-ai lib
210, integration 16; **grand total 1085**.

After A7d (Linux, all passing):

| Package | lib | bin | integration | total |
|---|---:|---:|---|---:|
| rrg (root) | 195 + 46 + 9 + 3 + 4 + 2 across its targets | — | — | **259** |
| gev | **503** | 7 | **18** (ai_a7a 5, golden 2, highlight 9, state_cli 2) | **528** |
| gev-ai | **277** | — | **21** (ai_client 6, ai_host_proof 5, ai_real_provider 2, ai_session 5, ai_stored 3) | **298** |
| **Grand total** | | | | **1085 = baseline 1085** |

The moves account for every delta: gev lib −67 = manage 63 +
aistate 4; gev-ai lib +67 the same; the host proof's 5 move from
gev integration to gev-ai integration. No test was added or
removed. All three packages also build and test **independently**
(`cargo test` inside each package directory, green).
`cargo check --all-targets` is clean in gev and gev-ai; the
warning set is unchanged in substance (gev lib 1 / lib-test 2,
gev-ai lib 1 — manage's pre-existing `unused_mut` warning changed
attribution from gev to gev-ai with its module; no new warning
was introduced). Goldens are byte-untouched and did not move.

**Expected Windows:** grand total **1082** (the established −3
lib delta lives in the engine modules, hence in gev-ai's lib:
expected gev-ai lib **274**, gev lib 503, gev bin 7, gev
integration 18, gev-ai integration 21, root 259).

## Closure and footprint — measured, R4 discipline

- **gev-ai closure** (plan §7 method, inside `ai/`):
  **134 unique entries including gev-ai itself → 133 external
  crates** (130 incl. self on `--edges normal`) — **zero delta**
  from the A7c baseline; manage/aistate/statefile added no
  dependency. The boundary grep (above) finds no forbidden crate
  in the resolved tree. No dependency version or feature changed
  anywhere; no lockfile version line moved in any package.
- **Release footprints** (same methods): rrg **44,583,168 B —
  identical** (package untouched). gev **53,645,720 B** vs the
  A7c baseline 53,645,488 B = **+232 B**, measured — linkage
  noise from the call-site migration, reported as measured and
  not netted against anything (R4).
- **AI PTY smoke: 67/67** against this tree's release gev
  (scratch + log in `~/workspace/a7d-smoke/`). Note: the
  canonical harness copy in `~/workspace/rrg-tui-screenshots/`
  still points its `BIN` at the old `rrg-tui` checkout — the
  run used the A7c smoke copy whose `BIN` names this tree, as
  at A7c; an earlier attempt against the stale path tested the
  wrong binary and was discarded.

## What A7d deliberately did not do

No provider-resolution consolidation (A7e — mandatory before
A7 acceptance, separately checkpointed); no `gev open` or any
other command surface (A8); no binary in gev-ai (it is strictly
an internal library); no configuration-format, authentication
(A6g behaviour preserved throughout), or gevcard change; no new
dependency. **Stopped for Jojo's review and Windows
verification. A7e not begun.**
