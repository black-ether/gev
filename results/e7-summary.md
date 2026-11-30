# E7 — ablations (mock BM25 selector, 42 queries)

Deltas are vs the `auto` baseline row. `tier_mix` is the tier actually used across the ~420 files in the condition (forced tiers fall back: `--tier treesitter` falls back to profile then generic; `--tier profile` to generic).

| condition | hit@1 | hit@3 | hit@5 | Δh@1 | Δh@5 | mean tokens | test h@1 | test h@5 | where h@1 | how h@1 |
|---|---|---|---|---|---|---|---|---|---|---|
| auto | 0.571 | 0.738 | 0.81 | +0.000 | +0.000 | 12380.2 | 0.594 | 0.844 | 0.69 | 0.308 |
| treesitter | 0.571 | 0.738 | 0.81 | +0.000 | +0.000 | 12380.2 | 0.594 | 0.844 | 0.69 | 0.308 |
| profile | 0.5 | 0.69 | 0.738 | -0.071 | -0.072 | 12646.2 | 0.469 | 0.719 | 0.552 | 0.385 |
| generic | 0.214 | 0.357 | 0.381 | -0.357 | -0.429 | 46807.2 | 0.219 | 0.406 | 0.276 | 0.077 |
| no-merge | 0.571 | 0.738 | 0.81 | +0.000 | +0.000 | 12390.9 | 0.594 | 0.844 | 0.69 | 0.308 |
| no-split | 0.571 | 0.738 | 0.833 | +0.000 | +0.023 | 12188.6 | 0.594 | 0.844 | 0.69 | 0.308 |
| no-filler | 0.571 | 0.81 | 0.905 | +0.000 | +0.095 | 8539.5 | 0.594 | 0.906 | 0.69 | 0.308 |
| no-comment | 0.69 | 0.762 | 0.81 | +0.119 | +0.000 | 9923.6 | 0.719 | 0.844 | 0.828 | 0.385 |
| name-only | 0.381 | 0.524 | 0.667 | -0.190 | -0.143 | 9853.4 | 0.406 | 0.719 | 0.448 | 0.231 |

## Tier actually used (file counts over the condition's file set)

- auto: generic:49;profile:5;treesitter:280
- treesitter: generic:49;profile:5;treesitter:280
- profile: generic:49;profile:285
- generic: generic:334
- no-merge: generic:49;profile:5;treesitter:280
- no-split: generic:49;profile:5;treesitter:280
- no-filler: generic:49;profile:5;treesitter:280
- no-comment: generic:49;profile:5;treesitter:280
- name-only: generic:49;profile:5;treesitter:280

## Notes

- no-filler / no-comment / name-only are outline-content ablations (no CLI flag exists); tiers, no-merge and no-split use real CLI flags.
- Mean tokens here is the BM25 doc-text size (chars/4), not the rendered outline size from E6 — the two are not directly comparable; use the deltas within this table.

