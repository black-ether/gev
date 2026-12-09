# A7a — Recovery Record

**Stage:** A7a — characterisation and scaffolding, NO MOVES
(plan `~/workspace/rrg-a7-plan.md` §8, as amended by Jojo's approval
record of 2026-12-07: six decisions accepted as recommended, plus
requirements R1–R4). Baseline `56e7aa9` (A6h). **No production code
changed** — tests and this document only (the CI step is prepared
but unlanded; see the CI section). A7b has NOT begun.

## What was pinned (all new pins additive and named)

### State render bytes (`tui/src/state.rs`, unit pins)

- `a7a_fully_stated_state_file_render_bytes` — every known key
  stated at once (viewer triple, AI pick, two model overrides, a
  Stored fallback carrying its auth lines, an Env fallback keeping
  the legacy bytes, one `[[ai_blocked]]` record): the exact bytes
  the current single writer produces. This is the baseline A7b's
  split must reproduce semantically; any render-order re-basing in
  A7b must name this pin (and the next) individually.
- `a7a_ai_only_state_file_render_bytes` — no viewer key stated: the
  file is exactly the AI slice's sections, no leading viewer lines,
  no invented defaults — the second-host shape.
- The viewer-only shape was already pinned byte-exactly by the
  pre-existing `write_with_an_empty_ai_slice_is_the_historical_format`
  and `save_then_load_round_trips_and_creates_the_directory`; A7a
  adds no duplicate.

### R1 concurrency baseline (`tui/src/state.rs`)

- `a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_unknowns`
  — two processes writing DISJOINT owner key sets through the one
  transaction machinery (viewer child: compact/comments; AI child:
  pick + model override; 10 transactions each, start-gated, the
  established re-exec harness), over a file that also carries an
  unknown top-level scalar, an unknown top-level table, and an
  unknown field nested inside an `[[ai_providers]]` entry. **Result:
  current behaviour already satisfies R1's semantic requirement** —
  both writers' final values land and every unknown survives
  semantically. No finding, no fix; this is the baseline A7b must
  preserve. (The same-slice companion,
  `two_processes_disjoint_ai_slice_updates_both_survive`, pre-dates
  A7a.)

### Assembly-copy agreement (`tui/tests/ai_a7a.rs`, integration pins)

The load → merge → thread-blocks → resolve assembly exists in four
copies (plan §4.2). The three copies reachable through the public
surface are re-assembled side by side and pinned to agree:

- `a7a_assembly_copies_agree_on_plain_and_fallback_selections` —
  panel shape (`ai_reresolve`'s steps), manage shape
  (`send_path_cfg`'s steps), and host shape (A6h proof's steps)
  produce identical `AiConfig`s for the config-selector pick and
  for a state-fallback (Stored) pick.
- `a7a_assembly_copies_agree_on_a_blocked_selection` — the
  security-sensitive input: the pick names a provider a removal
  blocked, with a promoted twin standing in the fallback list.
  Every shape produces the same blocked stand-in (same name, same
  reason, **no endpoint**) — never the twin's definition.
- `a7a_assembly_model_override_is_the_only_input_difference` —
  characterises the one honest divergence: the host shape passes
  the remembered model override into `resolve`, the panel/manage
  shapes pass `None` at this step (the panel applies its override
  through its own second resolve — the A6a group-2 shape). With an
  override present, host and panel agree in every field except
  `model`, which is exactly the override. A7e's shared
  resolve-for-use operation (complete-snapshot form, R2) starts
  from this characterised seam.

**Recorded gap (not forced):** the panel's own copy lives behind
`Model` and cannot be driven from an integration test without
production changes. Its agreement with the engine assembly is
pinned where it honestly lives — the in-crate A6a group-2
equivalence tests (`a6a_assert_equivalent` and its cells), which
pass unchanged. A7a pins the three public copies against each
other and relies on those in-crate pins for the fourth; A7e's
migration of the panel onto the shared operation closes the gap
structurally.

### Boundary check, initial form (`tui/tests/ai_a7a.rs`)

- `a7a_engine_sources_name_no_editor_or_rendering_crate` — plan §6
  check 3 in initial (test) form: the `ai_engine` tree and
  `manage.rs` contain none of `ratatui`, `crossterm`, `syntect`,
  `tree_sitter`, `tree-sitter`, `crate::app`, `crate::theme`,
  `rrg::`. Scope note, stated plainly: `state.rs` is NOT yet in
  scope — it still names `crate::theme` (the `PresetId` seam A7b
  removes); that is the known exception, not a new finding.

## The corrected boundary assertion (R3)

The plan §6 check-2 pattern as proposed —
`grep -E '^(rrg|gev|ratatui|crossterm|syntect|tree-sitter)'` —
matches `gev-ai` itself (`gev` is a prefix of `gev-ai`) and would
fail on the crate it guards. Corrected form, demonstrated on a
sample tree (old pattern: 5 hits incl. `gev-ai`; corrected: the 4
real hits, `gev-ai` excluded):

```bash
cargo tree -p gev-ai --prefix none --edges normal \
  | grep -E '^(rrg|gev|ratatui|crossterm|syntect) |^tree-sitter($|-)' \
  && { echo "forbidden crate in the gev-ai closure"; exit 1; } || true
```

The trailing space anchors exact crate names (`gev ` cannot match
`gev-ai `); the tree-sitter family is matched by its name prefix
(`tree-sitter`, `tree-sitter-rust`, …). This command lands in CI
at A7d with the crate; at A7a there is no `gev-ai` package for it
to run against, and it is recorded here rather than faked.

## CI (initial form — prepared, landing blocked on token scope)

The intended change: `.github/workflows/test.yml` gains one step —
the gev package (`tui/`) built and tested independently
(`cargo test --all` in `tui/`), beside the existing root-package
step (previously CI ran only the root package, so gev was never
independently built in CI). The three-package form (rrg, gev,
gev-ai + the closure check above) lands when the third package
exists (A7c/A7d).

**It is prepared but NOT landed in this checkpoint:** GitHub
rejected the push — the VM's `gh` OAuth token (scopes
gist/read:org/repo) lacks the `workflow` scope, so no push from
this VM may create or update a workflow file. The exact change is
preserved as `~/workspace/rrg-a7a-ci-step.patch` (27 lines, YAML
validated); landing it needs Jojo to add the scope
(`gh auth refresh -s workflow`) or apply the patch himself. The
checkpoint's staged tip therefore contains no workflow change;
nothing else in A7a depends on it.

## Footprint baseline re-verification (§7 methods, at this tip)

Re-measured 2026-12-07 at `56e7aa9`+A7a (A7a changes no production
code; both release builds are fresh at the tip — cargo reports
nothing to rebuild):

| Quantity | Plan §7 | A7a re-measurement | Drift |
|---|---:|---:|---|
| gev release binary | 53,498,080 B | 53,498,080 B | none |
| rrg release binary | 44,583,168 B | 44,583,168 B | none |
| gev tree (unique name+version) | 249 (240 normal edges) | 249 (240) | none |
| rrg tree | 106 | 106 | none |
| gev lockfile packages | 395 | 395 | none |
| rrg lockfile packages | 119 | 119 | none |
| AI would-be closure (scratch probe, §7 method) | 134 incl. probe → 133 external | 134 → 133 | none |

## Counts (Linux, decomposed)

- Root: **259/259** unchanged (lib 195, cli 46, extraction 9+3,
  property 4, snapshots 2).
- tui lib **778/778** (775 + 3 new state pins), bin **7/7**,
  integration **38/38** (34 + 4 new in `ai_a7a`: ai_client 6,
  ai_host_proof 5, ai_real_provider 2, ai_session 5, ai_stored 3,
  ai_a7a 4, golden 2, highlight 9, state_cli 2). **tui total 823.**
- Expected Windows: lib **775**, bin 7, integration 38, **tui total
  820** (the 7 new tests are platform-neutral by construction: the
  cross-process pin reuses the established re-exec harness; byte
  pins and agreement pins are pure; the source-boundary pin walks
  paths via `PathBuf` joins).
- Goldens untouched. Warning set unchanged (no warning originates
  in A7a code; the lib/lib-test warnings are the pre-existing ones
  in `manage.rs` / `app`).
- PTY smoke: **not re-run** — A7a touches no panel or state
  production path (production code is byte-identical to `56e7aa9`);
  the 67/67 at `3938ed3`/`56e7aa9` stands, cited rather than
  re-claimed.

## Findings

None against current behaviour. Two recorded items, both already
known and now pinned: (1) the panel assembly copy is reachable
only through its in-crate equivalence pins (gap above, closed
structurally at A7e); (2) `state.rs`'s `crate::theme` naming is
the boundary check's one scoped-out exception until A7b.

## Stop

A7a stops here for Jojo's review + Windows verification. A7b (the
state split) has NOT begun.
