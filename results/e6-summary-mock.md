# E6 — end-task test (mock BM25 selector + baselines)

Candidate set per query: GT file + 9 same-language distractors from the same repo (10 files, depth-2 outline). Whole-file hit@k = 1.0 by construction (ceiling); its row exists to show the token cost the outline avoids.

## dev (n=10)

| method | hit@1 | hit@3 | hit@5 | mean tokens read |
|---|---|---|---|---|
| outline | 0.5 | 0.7 | 0.7 | 10903.7 |
| ctags | 0.6 | 0.8 | 0.9 | 3432.0 |
| first50 | 0.1 | 0.1 | 0.1 | 3035.6 |
| whole | 1.0 | 1.0 | 1.0 | 37843.2 |

## test (n=32)

| method | hit@1 | hit@3 | hit@5 | mean tokens read |
|---|---|---|---|---|
| outline | 0.594 | 0.75 | 0.844 | 12920.2 |
| ctags | 0.719 | 0.844 | 0.875 | 5653.0 |
| first50 | 0.031 | 0.031 | 0.031 | 3637.0 |
| whole | 1.0 | 1.0 | 1.0 | 69607.7 |

## all (n=42)

| method | hit@1 | hit@3 | hit@5 | mean tokens read |
|---|---|---|---|---|
| outline | 0.571 | 0.738 | 0.81 | 12440.1 |
| ctags | 0.69 | 0.833 | 0.881 | 5124.2 |
| first50 | 0.048 | 0.048 | 0.048 | 3493.8 |
| whole | 1.0 | 1.0 | 1.0 | 62044.8 |

Per-query traces: results/e6-traces/<qid>.json; outlines: <qid>-outline.txt.
