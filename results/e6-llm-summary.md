# E6 — real-LLM leg (Qwen2.5-Coder-0.5B-Instruct Q4_K_M)

Model: `eval/models/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf`
(491,400,064 B, sha256
`1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32`),
downloaded 2026-11-30, gitignored (never committed). Server:
`llama-server -m eval/models/... -c 8192 -t 2 --port 8080 --host
127.0.0.1`, CPU, ~50–78 tok/s prompt processing. Harness:
`eval/e6_llm.py`. 5-file candidate set (GT file + first 4
distractors), depth-2 outline, temperature 0, max_tokens 96.
Prompt-token cap 6,800 real tokens measured with `/tokenize`
(chars/4 underestimates by up to ~2x on comment-heavy outlines;
e.g. e6-03: 3,088 chars/4 → 5,358 real tokens). File order shuffled
(seed 7) so the GT file is not first — see "the GT-first leak" below.

## Variant A — free-form JSON (dev only)

System prompt: return a JSON array of up to 5 ids, ranked by
relevance not file order, with an example shape. Result: **5/5
included dev queries produced no valid output** (`note=no-array`,
parsed 0, dropped 1 each). The model enumerates section ids in file
order (`"ast#1", "ast#2", ...`), truncates them to bare basenames
(`ast#1` is not a valid `path#id`), and hits the 96-token cap before
closing the array, so the `\[.*?\]` regex finds no `]`. Wall times
23–85 s; prompt tokens 1,609–5,358. Excluded on dev: e6-04 (8,276
chars/4), e6-06 (19,720), e6-07 (5,076), e6-09 (16,568).
(The first dev-A run was killed by a 300 s timeout I set too low;
its output was lost to buffering — no `-u`. The rerun was killed by
my own `pkill -f "e6_llm.py --variant A"`, which also SIGTERM'd my
exec session. Both runs are superseded by variant C.)

## Variant B — one-shot example (not run)

Skipped deliberately: variant A's failure was structural
(enumeration + truncation), not prompt wording, so an example would
not fix it. The grammar (variant C) addresses the actual failure.

## Variant C — GBNF grammar constraining output to valid ids

Grammar: `root ::= "[" ws id ("," ws id){0,4} ws "]"` where `id` is
one of the candidate `path#id` strings. The model still chooses
WHICH ids — that choice is what is measured. Verified first in
isolation: a grammar-constrained call returned exactly
`["app.py#1", "app.py#2", "util.py#1"]` in 19 completion tokens.
(A `json_schema` response_format test did NOT work as expected:
it returned a `{"app.py#1": "foo", ...}` object — the schema was
not enforced as an array.)

### The GT-first leak (dev, first C run)

The first C dev run listed the GT file first in the outline. The
model returned the first file's `#1`–`#5` on every query, giving
h@5 = 0.167 (1/6: e6-01, GT `diff/index.js#4`, inside the first
five). That hit is a positional artifact, not selection. The run
is preserved as `results/e6-llm-C-dev-gtfirst.json` and is NOT the
reported number. All runs below shuffle file order (seed 7).

### Results (shuffled file order)

| run | file | n | LLM h@1 | LLM h@3 | LLM h@5 | mock5 h@1 | mock5 h@5 | mean prompt tok | mean wall |
|---|---|---|---|---|---|---|---|---|---|
| dev C | `e6-llm-C-dev.json` | 6 | 0.000 | 0.000 | 0.000 | 0.667 | 0.667 | 3,512 | 52.7 s |
| test C | `e6-llm-C-test.json` | 14 | 0.000 | 0.000 | 0.000 | 0.500 | 0.786 | 4,291 | 63.8 s |
| dev C no-comment | `e6-llm-C-dev-nocomment.json` | 7 | 0.000 | 0.000 | 0.000 | 0.571 | 0.714 | 3,367 | 46.3 s |

Parse validity: 27/27 `ok`, 0 dropped ids. Mean completion tokens
57–61. One duplicate id (e6-11, `call.go#1` twice → parsed 4) —
the grammar does not forbid repeats.

**The model scores 0/20 unique included queries at every k**
(dev 6 + test 14; the no-comment run re-uses 7 of the dev queries).
On every query it returns the first file's first sections in
order, whatever the question — e.g. e6-02 picks
`test_blog.py#1`–`#5` for "how does Flask dispatch a request".
The no-comment contrast changes nothing: it still picks the
first file's `#1` on all 7 queries. BM25 on the same 5-file
outlines gets h@1 0.50–0.67, so the outlines carry the signal;
this 0.5B model cannot use it in this prompting setup. This is a
capability finding about the model, not a defect in the outline.

### Exclusions (prompt > 6,800 real tokens)

- dev: 4/10 — e6-04 (11,239), e6-06 (26,992), e6-07 (6,849),
  e6-09 (24,383).
- test: 18/32 — e6-13 (12,732), e6-15 (7,833), e6-17 (18,933),
  e6-18 (7,814), e6-21 (9,277), e6-22 (9,647), e6-23 (49,411),
  e6-27 (8,678), e6-28 (19,398), e6-29 (11,223), e6-30 (10,288),
  e6-31 (8,281), e6-32 (23,851), e6-33 (16,737), e6-35 (28,990),
  e6-39 (9,827), e6-41 (10,827), e6-42 (26,385).
- dev no-comment: 3/10 — e6-04 (10,080), e6-06 (26,961), e6-09
  (21,335). Stripping comments let e6-07 fit (6,312 tokens).

56% of test queries do not fit an 8k context as 5-file depth-2
outlines. For this model class the candidate set would need to be
smaller (fewer files, depth 1, or both). The cap (6,800) was kept
identical across dev and test for comparability; raising it toward
the 8,192 hard ceiling (~7,900) would admit only the two
just-over queries (e6-15, e6-18) and was not done mid-run.
