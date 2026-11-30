#!/usr/bin/env python3
"""E6 real-LLM leg: Qwen2.5-Coder-0.5B-Instruct Q4_K_M through the
local llama.cpp server (http://127.0.0.1:8080, 8k context, 2 threads,
temperature 0).

Candidate set: GT file + FIRST 4 distractors (5 files, depth-2
outline) — NOT the 10-file set the mock selector uses, because the
10-file outlines (mean 12,440 chars/4 tokens, max 45,264) do not fit
an 8k context. Queries whose 5-file outline exceeds 5,000 chars/4
tokens (~6,750 real tokens, leaving room for the answer) are
excluded and recorded; see results/e6-llm-summary.md. The mock
selector is re-run on the same 5-file sets in this script so the
mock-vs-LLM comparison is matched.

Prompt variants (tuned on dev only, never on test):
  A: JSON-array output, "at most 5, ranked by relevance, not file
     order", with an example shape.
  B: A plus a one-shot worked example (tiny outline, different file).

Output validation: parse the model's JSON; keep only entries of the
form `path#id` present in the candidate set; record raw output,
parsed ids, dropped/invalid entries, and the server-reported token
counts + wall time per query.

Usage: python3 eval/e6_llm.py --variant A|B [--split dev|test]
Requires the server already running (see eval/TOOLING.md).
"""
import argparse
import json
import random
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import CORPUS, ROOT, flatten, rrg_json, tokens_proxy
from e6 import BM25, relpath

EVAL = ROOT / "eval"
TRACES = ROOT / "results" / "e6-traces"
SERVER = "http://127.0.0.1:8080/v1/chat/completions"
MAX_OUTLINE_TOKENS = 5000  # chars/4; ~6,750 real tokens, fits 8k ctx
MAX_GEN_TOKENS = 96

SYS_A = ("You are a code navigation assistant. Given a question and a "
         "code outline (one section per line, formatted as "
         "`path#id kind description Lstart-end`), reply with ONLY a "
         "JSON array of up to 5 section ids, most relevant first, e.g. "
         "[\"src/app.py#12\", \"src/util.py#3\"]. Rank by relevance to "
         "the question, NOT by file order. Do not enumerate all "
         "sections. Output the JSON array and nothing else.")
EXAMPLE = ('\n\nExample:\nQuestion: Where is the function parse_args defined?'
           '\nOutline:\ncli/main.py#1 fn def main(): L1-9\n'
           'cli/main.py#2 fn def parse_args(argv): L11-20\n'
           'cli/util.py#1 fn def log(msg): L1-5\nAnswer: ["cli/main.py#2"]')
SYS_B = SYS_A + EXAMPLE

# Variant C: same prompt as A, but the output is constrained by a
# GBNF grammar to a JSON array of 1-5 ids drawn from the candidate
# set only. Variant A failed structurally (5/5 dev queries produced
# no valid output): the 0.5B model enumerates section ids in file
# order ("ast#1", "ast#2", ...) and hits the token cap before
# closing the array, and it also truncates ids to bare basenames.
# The grammar fixes the format; the model still chooses WHICH ids,
# which is what is measured. Variant B (one-shot example) was not
# run: A's failure was enumeration/truncation, not prompt wording.
SYS_C = SYS_A


def build_grammar(keys):
    """GBNF: a JSON array of 1-5 ids, each one of the candidate keys."""
    alts = " | ".join('"' + k.replace("\\", "\\\\").replace('"', '\\"')
                      + '"' for k in sorted(keys))
    return ('root ::= "[" ws id ("," ws id){0,4} ws "]"\n'
            f'id ::= "\\"" ({alts}) "\\""\n'
            'ws ::= " "?')


TOKENIZE = "http://127.0.0.1:8080/tokenize"
MAX_PROMPT_TOKENS = 6800  # real tokens; leaves room for 96 gen + template


def count_tokens(text):
    body = json.dumps({"content": text}).encode()
    req = urllib.request.Request(TOKENIZE, data=body,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return len(json.load(r)["tokens"])


def chat(system, user, grammar=None):
    body = {"model": "qwen2.5-coder-0.5b-instruct-q4_k_m",
            "messages": [{"role": "system", "content": system},
                         {"role": "user", "content": user}],
            "temperature": 0, "max_tokens": MAX_GEN_TOKENS}
    if grammar is not None:
        body["grammar"] = grammar
    data = json.dumps(body).encode()
    req = urllib.request.Request(SERVER, data=data,
                                 headers={"Content-Type": "application/json"})
    t0 = time.time()
    with urllib.request.urlopen(req, timeout=900) as r:
        resp = json.load(r)
    return resp, time.time() - t0


def parse_output(raw, valid_keys):
    """Return (kept_ids, dropped_entries, method_note)."""
    import re
    kept, dropped = [], []
    m = re.search(r"\[.*?\]", raw, re.DOTALL)
    if m is None:
        return kept, [f"no JSON array in output: {raw[:120]!r}"], "no-array"
    try:
        arr = json.loads(m.group(0))
    except json.JSONDecodeError:
        return kept, [f"unparsable array: {m.group(0)[:120]!r}"], "bad-json"
    if not isinstance(arr, list):
        return kept, ["array is not a list"], "not-list"
    for entry in arr:
        if not isinstance(entry, str):
            dropped.append(f"non-string entry: {entry!r}")
            continue
        if entry in valid_keys:
            if entry not in kept:
                kept.append(entry)
        else:
            dropped.append(f"not in outline: {entry}")
    return kept, dropped, "ok"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--variant", choices=("A", "B", "C"), required=True)
    ap.add_argument("--split", choices=("dev", "test"), required=True)
    ap.add_argument("--no-comment", action="store_true",
                    help="strip attached // comments from outline lines "
                    "(E7 contrast: comments hurt BM25 h@1)")
    args = ap.parse_args()
    system = {"A": SYS_A, "B": SYS_B, "C": SYS_C}[args.variant]

    queries = [q for q in json.loads((EVAL / "e6-queries.json").read_text())
               if q["split"] == args.split]
    files = set()
    for q in queries:
        files.add(q["gt_file"])
        files.update(q["distractors"][:4])
    outlines, _ = rrg_json(sorted(files), depth=2, tier="auto")
    by_file = {o["path"]: o for o in outlines}

    out_path = ROOT / "results" / (
        f"e6-llm-{args.variant}-{args.split}"
        f"{'-nocomment' if args.no_comment else ''}.json")
    records, excluded = [], []
    shuffle_rng = random.Random(7)
    for q in queries:
        fs = [q["gt_file"]] + q["distractors"][:4]
        # Shuffle file order (seeded): the GT file must NOT come
        # first, or the model's first-file bias leaks the answer.
        # Sections within a file stay in file order.
        shuffle_rng.shuffle(fs)
        lines, sections = [], {}
        for f in fs:
            for depth, s in flatten(by_file[f]["sections"], max_depth=2):
                key = f"{relpath(f)}#{s['id']}"
                sections[key] = s
                line = (f"{key} {s['kind']} {s['description']} "
                        f"L{s['start_line']}-{s['end_line']}")
                if s.get("comment") and not args.no_comment:
                    line += f" // {s['comment']}"
                lines.append(line)
        outline = "\n".join(lines)
        otok = tokens_proxy(outline)
        gt_key = f"{relpath(q['gt_file'])}#{q['gt_section_id']}"
        user = f"Question: {q['query']}\n\nOutline:\n{outline}"
        # Real-token cap via the server's tokenizer (chars/4
        # underestimates by up to ~2x on comment-heavy outlines).
        if args.variant == "C":
            try:
                real_tok = count_tokens(system + "\n" + user)
            except Exception as e:
                print(f"{q['qid']} tokenize failed: {e}; using chars/4")
                real_tok = None
            if real_tok is not None and real_tok > MAX_PROMPT_TOKENS:
                excluded.append({"qid": q["qid"],
                                 "reason": "prompt too big (real tokens)",
                                 "prompt_tokens": real_tok,
                                 "outline_tokens_chars4": round(otok, 1)})
                print(f"{q['qid']} EXCLUDED prompt {real_tok} real tokens")
                continue
        elif otok > MAX_OUTLINE_TOKENS:
            excluded.append({"qid": q["qid"], "reason": "outline too big",
                             "outline_tokens_chars4": round(otok, 1)})
            print(f"{q['qid']} EXCLUDED outline {otok:.0f} tokens")
            continue
        grammar = build_grammar(sections) if args.variant == "C" else None
        resp, dt = chat(system, user, grammar)
        raw = resp["choices"][0]["message"]["content"]
        usage = resp.get("usage", {})
        kept, dropped, note = parse_output(raw, set(sections))
        # Matched mock selector on the same 5-file set.
        docs = [(k, f"{Path(k.split('#')[0]).name} {s['kind']} "
                 f"{s['description']} {s.get('comment') or ''}")
                for k, s in sections.items()]
        top_mock = BM25(docs).rank(q["query"])
        rec = {"qid": q["qid"], "split": q["split"], "type": q["type"],
               "query": q["query"], "gt": gt_key,
               "file_order": [relpath(f) for f in fs],
               "outline_tokens_chars4": round(otok, 1),
               "prompt_tokens": usage.get("prompt_tokens"),
               "completion_tokens": usage.get("completion_tokens"),
               "wall_s": round(dt, 1),
               "raw_output": raw, "parsed": kept,
               "dropped": dropped, "parse_note": note,
               "mock_top5_5file": top_mock,
               "hit_llm": {k: gt_key in kept[:k] for k in (1, 3, 5)},
               "hit_mock_5file": {k: gt_key in top_mock[:k]
                                  for k in (1, 3, 5)}}
        records.append(rec)
        print(f"{q['qid']} {dt:.0f}s prompt_tok={usage.get('prompt_tokens')} "
              f"hit@1={rec['hit_llm'][1]} hit@5={rec['hit_llm'][5]} "
              f"mock5 h@1={rec['hit_mock_5file'][1]} note={note} "
              f"parsed={len(kept)} dropped={len(dropped)}")
    out_path.write_text(json.dumps({"variant": args.variant,
                                    "split": args.split,
                                    "records": records,
                                    "excluded": excluded}, indent=1))
    n = len(records)
    if n:
        print(f"variant {args.variant} {args.split}: n={n} "
              f"LLM h@1={sum(r['hit_llm'][1] for r in records)/n:.3f} "
              f"h@3={sum(r['hit_llm'][3] for r in records)/n:.3f} "
              f"h@5={sum(r['hit_llm'][5] for r in records)/n:.3f} | "
              f"mock5 h@1={sum(r['hit_mock_5file'][1] for r in records)/n:.3f} "
              f"h@5={sum(r['hit_mock_5file'][5] for r in records)/n:.3f} | "
              f"mean wall={sum(r['wall_s'] for r in records)/n:.1f}s "
              f"excluded={len(excluded)}")


if __name__ == "__main__":
    main()
