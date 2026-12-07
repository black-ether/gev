# A7F — HALTED at the S4 verification gate (finding, no fix landed)

Baseline: `windows-w5-verify` @ `2fc1d45` (A7e @ `cafa57d` + the
CI workflow commit). This record is staged on `wip/a7f-checkpoint`
only; `windows-w5-verify` does not move. **No production code was
changed, no test was added or removed, and the tree is byte-identical
to the baseline apart from this file** (gev lib re-verified green at
the baseline count, 503/503, after the investigation probes were
reverted).

Approval condition (Jojo): A7f was approved as a separate
checkpoint before final A7 acceptance, *subject to A7e Windows
verification* — Jojo's Windows run at the A7f tip would have covered
the combined A7e+A7f line, the established pattern. The checkpoint
halted before implementation (below), so there is no combined line
to verify yet.

## 1. S4 verdict — the brief's claim is FALSE

Jojo's S4 term required verifying the brief's claim that **no
outstanding `SetAiProviders` diff can occur at panel open**, and
stopping to report if the claim is false. It is false — in the
derived-diff sense that matters — and the checkpoint stops here,
before any design work around it.

### The half of the claim that holds (grep-verified)

The panel never authors provider definitions. In production code,
the working slice's `providers` and `blocked` fields are mutated
nowhere: `state_ai` is assigned only at `attach_state`
(`prefs.rs`, working and known set from the same stored slice) and
at `ai_reload_state` (`ai_panel.rs`, working and known both set to
the fresh slice). The only direct working-slice mutations are the
pick (`state_ai.provider = …`, three sites) and model overrides
(`state_ai.set_model`, two sites) — preference class, exactly as
the brief said. No panel code path writes a stale provider list
*deliberately*.

### The mechanism the brief's reasoning missed: the commit fold

`state_ops()` does not read a queue; it *derives* the outstanding
ops by diffing the working slice against the known slice. And the
known slice moves without the working slice on **every committed
AI transaction**: `note_ai_commit` (`prefs.rs`) folds the commit
wholesale —

```rust
self.state_ai_known = Some(commit.state.clone());
```

`commit.state` is the fresh file contents with the transaction's
ops applied. So whenever this process lands *any* AI write (a
pick, a model override) while another process has changed a field
the write did not touch, the fold adopts the other process's value
into `known` for that field while `working` keeps this process's
older value. The next `state_ops()` derivation then reports a diff
on the untouched field — an outstanding op that is **not user
intent in this process; it is a fold artefact**. This can stand
outstanding at panel open (the panel need never have been opened
when it arose), contradicting the claim.

### Probe evidence (scratch tests, run, then reverted)

Two probes were written against the baseline, run, and reverted;
both failed in exactly the shape the mechanism predicts. The full
probe sources are preserved below the verdict summary.

**Probe 1 — providers (the S4 field itself).** Attach with
`providers = [X]` (working == known). Process B adds fallback
provider Y to the file. A lands a pick through the ordinary
`persist_state` path: the preference transaction applies to the
fresh file and the fold adopts `[X, Y]` into `known`; `working`
still holds `[X]`. The next strict-including flush (the probe used
`flush_state_on_exit`) derives `SetAiProviders([X])`, lands it,
and **Y is deleted from the file** — another process's provider
definition clobbered by a stale list nobody authored. Observed
final file: `ai_provider = "X"` with a single `[[ai_providers]]`
entry for X; the assertion "B's provider survives" failed.

**Probe 2 — the pick (same fold, preference field).** A lands pick
X. B changes the on-disk pick to Y. A lands an unrelated model
override: the fold adopts Y into `known`, `working` keeps X, and
the derived `SetAiProvider(X)` re-asserts A's old pick at the next
flush — observed final file `ai_provider = "X"`, B's pick
reverted. The model-override field derives the same way (the diff
iterates working models against known), so all three diffed AI
fields can carry fold artefacts, not only the strict one.

### Why this halts the checkpoint (implications, not a design)

1. **The reconcile as briefed cannot source its "outstanding
   intent" from `state_ops()`.** The brief's step 1 computes the
   outstanding preference ops from the (known, working) pair and
   step 4 re-applies them after adopting fresh state. After a
   fold, that derived set mixes genuine unlanded intent with fold
   artefacts; re-applying the artefacts would override the other
   process's *later, landed* same-field changes with this
   process's *already-landed* values — the opposite of the
   approved conflict rule, which covers unlanded intent only.
2. **The strict artefact is dangerous even without panel open.**
   Probe 1's clobber happened on the ordinary persist/exit-flush
   path: an outstanding derived `SetAiProviders(stale)` deletes
   the other process's fallback definitions whenever any later
   strict-including flush runs. This is a cross-process integrity
   hazard adjacent to W1 (same family: the held slice pair vs the
   fresh file), reachable whenever two gev processes share a state
   file and one of them writes AI state — no panel re-open is
   required.
3. **Jojo's S1 safeguard interacts directly.** A reconcile that
   re-applied derived ops wholesale could restore a removed
   provider definition (if the stale working list still names it)
   — S1 forbids exactly that. Filtering re-applied ops against
   fresh removals/blocks (the S1/S2 design) would contain the
   strict artefact, but the artefact's existence *outside* the
   reconcile (point 2) means the panel-open fix alone would not
   close the hazard the S4 check uncovered.

**The decision Jojo needs to make** (no recommendation is made
here, per the stop-and-report term): how the diff machinery should
distinguish authored intent from fold artefacts — or whether the
fold itself should change (e.g. what a commit is allowed to adopt
into `known` for fields its ops did not touch) — before the
reload-and-reconcile design is re-based on a verified picture of
the pending set. The W1 fix itself (reload at panel open) is not
impugned by this finding; its step-1 input is.

## 2. What was NOT done

- No reload-and-reconcile implementation (halted at S4, above).
- S3's fail-closed definition and behaviour were not implemented.
  For the record, the load taxonomy the definition would have been
  built from: the AI slice's loads (`aistate::load_from_path`,
  the host's `state::load_from_path`) are infallible tolerant
  reads — read error → empty slice, unparseable document → empty
  slice, per-field tolerance within a parseable document — while
  the transaction machinery's `StateError` taxonomy
  (`LockUnavailable` / `LockContended` / `ReadFailed` /
  `BackupFailed` / `PreCommit`, with malformed content recovered
  inside a transaction by backup-and-proceed) covers writes only.
  Any checked read for S3 is therefore new surface whose shape
  belongs to the same decision as §1.
- No counts changed: grand total remains 1085 (Linux) at the
  baseline, expected Windows 1082. Goldens untouched. The PTY
  smoke was not run — no production code changed.

## 3. W2 — unresolved pre-release security requirement (recorded)

Per Jojo's classification, recorded here as required:

**W2 (an already-open panel's installed session config predates
another process's provider removal and block) remains UNRESOLVED
and is a pre-release security requirement.** It is inherent to the
A5 resolve-once snapshot design: a panel that is already open when
process B removes the selected provider and records the block
keeps sending under the config it resolved at open (or at its last
re-resolution) until it re-resolves. A7f explicitly does not
address W2, and neither did A7e; closing it would need a send-time
freshness rule, which no approved checkpoint currently scopes.
It must be resolved — or explicitly accepted as a documented
residual risk by Jojo — before release. A pointer to this record
was added to the A7 plan's approval record
(`~/workspace/rrg-a7-plan.md`).

## 4. Probe sources (preserved verbatim, reverted from the tree)

Both probes were appended to `tui/src/app/tests.rs` for the
investigation and reverted with `git checkout` afterwards; the
tree's test file is byte-identical to the baseline.

```rust
#[test]
fn scratch_s4_fold_divergence_probe() {
    let (dir, path) = state_home("s4-probe");
    let entry = |name: &str| {
        format!(
            "\n[[ai_providers]]\nname = \"{name}\"\nbase_url = \"http://localhost:9/v1\"\napi_key_env = \"\"\nmodel = \"\"\n"
        )
    };
    std::fs::write(&path, entry("X")).unwrap();
    let stored = crate::state::load_from_path(&path);
    assert_eq!(stored.ai.providers.len(), 1);
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), stored, false);
    // Process B adds fallback provider Y on disk.
    std::fs::write(&path, format!("{}{}", entry("X"), entry("Y"))).unwrap();
    // A lands a preference change (the pick) through the
    // ordinary persist path: the transaction applies to
    // the fresh file (which now lists X and Y) and the
    // commit fold adopts that list into `known`.
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    let after_pick = std::fs::read_to_string(&path).unwrap();
    assert!(after_pick.contains("\"Y\""), "B's provider survives A's pick:\n{after_pick}");
    // Working slice still holds the attach-time list.
    assert_eq!(m.state_ai.providers.len(), 1, "working list is the stale one");
    assert_eq!(
        m.state_ai_known.as_ref().unwrap().providers.len(),
        2,
        "known adopted the fresh list at the fold"
    );
    // Any later strict-including flush (exit flush here)
    // recomputes the diff: if a SetAiProviders(stale)
    // op is outstanding, it lands and Y disappears.
    m.flush_state_on_exit();
    let after_exit = std::fs::read_to_string(&path).unwrap();
    assert!(
        after_exit.contains("\"Y\""),
        "Y was clobbered by an outstanding stale SetAiProviders diff:\n{after_exit}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn scratch_s4_fold_divergence_probe_pick_variant() {
    let (dir, path) = state_home("s4-probe-pick");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    assert!(std::fs::read_to_string(&path).unwrap().contains("ai_provider = \"X\""));
    // B changes the pick on disk.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("ai_provider = \"X\"", "ai_provider = \"Y\"")).unwrap();
    // A lands a model override (an unrelated field).
    m.state_ai.set_model("X", "x/model-1");
    m.persist_state();
    assert_eq!(m.state_ai_known.as_ref().unwrap().provider.as_deref(), Some("Y"));
    assert_eq!(m.state_ai.provider.as_deref(), Some("X"));
    // The next strict-including flush would re-assert
    // the derived pick. Observe through the exit flush.
    m.flush_state_on_exit();
    let after = std::fs::read_to_string(&path).unwrap();
    assert!(
        after.contains("ai_provider = \"Y\""),
        "B's pick was clobbered by a fold-derived SetAiProvider:\n{after}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
```

Observed outcomes: probe 1 FAILED at the final assertion (file
after exit flush held only provider X — Y clobbered); probe 2
FAILED at the final assertion (file after exit flush held
`ai_provider = "X"` — B's pick reverted). Both failures are the
finding's evidence, not test defects: each probe's intermediate
assertions (the fold adopting the fresh values into `known`,
`working` retaining the older values) passed.
