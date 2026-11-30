# E6 — end-task test

42 queries (10 dev / 32 test) in `eval/e6-queries.json`: "where is X
defined" (symbol-derived, uniqueness-checked) and "how does X work"
(hand-chosen, GT verified in the depth-2 outline). Candidate set per
query: GT file + 9 same-language distractors from the same repo
(10 files, depth-2 outline). Mock selector is BM25 (k1=1.2, b=0.75,
camelCase splitting) over outline lines. Traces:
`results/e6-traces/<qid>.json` (+ `<qid>-outline.txt`).

## Mock BM25 selector vs baselines (10-file sets)

| split | method | hit@1 | hit@3 | hit@5 | mean tokens read |
|---|---|---|---|---|---|
| dev (n=10) | outline | 0.500 | 0.700 | 0.700 | 10,904 |
| dev | ctags | 0.600 | 0.800 | 0.900 | 3,432 |
| dev | first50 | 0.100 | 0.100 | 0.100 | 3,036 |
| dev | whole file | 1.000 | 1.000 | 1.000 | 37,843 |
| test (n=32) | outline | 0.594 | 0.750 | 0.844 | 12,920 |
| test | ctags | 0.719 | 0.844 | 0.875 | 5,653 |
| test | first50 | 0.031 | 0.031 | 0.031 | 3,637 |
| test | whole file | 1.000 | 1.000 | 1.000 | 69,608 |
| all (n=42) | outline | 0.571 | 0.738 | 0.810 | 12,440 |
| all | ctags | 0.690 | 0.833 | 0.881 | 5,124 |
| all | first50 | 0.048 | 0.048 | 0.048 | 3,494 |
| all | whole file | 1.000 | 1.000 | 1.000 | 62,045 |

Tokens are chars/4. Whole-file hit@k = 1.0 by construction (ceiling);
its row exists to show the token cost the outline avoids (~5x the
outline on test). By type on test: where — outline h@1 0.727 / h@5
0.864 vs ctags 0.864 / 0.955; how — outline h@1 0.300 / h@5 0.800 vs
ctags 0.400 / 0.700. The outline beats ctags only at how-h@5.
Outline misses on test: e6-12 (add_url_rule), e6-19 (sink), e6-21
(ColorError), e6-24 (Stats), e6-28 (addReplyProto).

## Real LLM leg — Qwen2.5-Coder-0.5B-Instruct Q4_K_M

Model: `eval/models/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf`
(491,400,064 B, sha256
`1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32`).
Server: `llama-server -c 8192 -t 2 --port 8080`, CPU, temperature 0,
max_tokens 96. 5-file candidate set (GT + first 4 distractors),
depth-2 outline, file order shuffled (seed 7) so the GT file is not
first. Prompt-token cap 6,800 real tokens, measured with the server's
`/tokenize` endpoint (chars/4 underestimates by up to ~2x on
comment-heavy outlines). Full detail: `results/e6-llm-summary.md`.

| run | n | LLM h@1 | LLM h@3 | LLM h@5 | mock5 h@1 | mock5 h@5 | excluded |
|---|---|---|---|---|---|---|---|
| dev, variant C (grammar) | 6 | 0.000 | 0.000 | 0.000 | 0.667 | 0.667 | 4 |
| test, variant C (grammar) | 14 | 0.000 | 0.000 | 0.000 | 0.500 | 0.786 | 18 |
| dev, variant C, no-comment | 7 | 0.000 | 0.000 | 0.000 | 0.571 | 0.714 | 3 |

**Result: the 0.5B model scores 0/20 unique included queries (0/27
runs) at every k.** It does not rank by relevance: on every query it
returns the first file's first sections (`#1`–`#5`) in order, whatever
the question. The no-comment contrast changes nothing — it is still
first-file-first-5. This is a model-capability result, not an
outline-quality result: BM25 on the same outlines gets h@1 0.50–0.67.
A second finding: 5-file depth-2 outlines frequently exceed an 8k
context — 18/32 test queries (56%) were excluded by the token cap, so
this candidate-set size does not fit this model class; depth 1 or
fewer files would be needed.

Variant A (free-form JSON, no grammar) failed on dev 5/5: the model
enumerated ids in file order, truncated them to bare basenames, and
hit the token cap before closing the array — no valid output. Variant
B (one-shot example) was not run: the failure was structural
enumeration/truncation, not prompt wording. Variant C constrains the
output with a GBNF grammar (array of 1–5 ids drawn from the candidate
set only): 27/27 parses valid, 0 dropped ids. One duplicate id
(e6-11, `call.go#1` twice) — the grammar does not forbid repeats.
